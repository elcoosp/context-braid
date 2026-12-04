# ContextBraid — Multi-Year Roadmap (v0.2.0 → v1.0 GA → v2.0)

> Generated plan for implementation by AI coding agents under human review. **219 milestone files** live in [`milestones/`](milestones/): `M0.md` (hardening) and `M1.md … M218.md`.  
> Baseline audited: commit `a5e9dd3` (v0.2.0, ~12 k lines). Plan date: 4 December 2026. Horizon: December 2026 – 2030.

## Table of contents

- 1. Purpose and how to use this plan
- 2. Vision, principles, personas, non-goals
- 3. Where we start: honest assessment of v0.2.0
- 4. Target architecture (v1.0)
- 5. Key decisions
- 6. Quality bars
- 7. Phases and timeline
- 8. Lanes, critical path and capacity
- 9. Milestone index
- 10. Track index
- 11. Agent operating protocol
- 12. Invariants registry
- 13. Risk register
- 14. Success metrics per phase
- 15. Dependency overview
- 16. Status tracking and change management
- Appendix A — Glossary
- Appendix B — Milestone file format

## 1. Purpose and how to use this plan

This roadmap turns ContextBraid — today a macOS Raycast cockpit that links Git repositories, editors and browser AI agents over a Unix socket — into a **finished, polished, fast and trustworthy product** that tracks every kind of AI agent a developer uses (web, CLI, editor), connects them to the right repositories, safely turns their output into reviewed code, and stays local-first with zero telemetry.

- **M0** is *hardening*: every bug, performance issue, unsafe pattern and doc/code contradiction found by auditing the code base (71 findings, each with file:line, fix and disposition). Nothing else starts until M0's exit gate is green.
- **M1–M218** are ordered milestones. Each file is a self-contained work order for an AI agent: goal, why, tasks, acceptance criteria, verification, risks, and a standard execution protocol.
- **Gates** (M32, M130, M160, M174, M201) certify a phase before the next one builds on it.
- Milestones are *sized* (S/M/L/XL ≈ 2/4/8/15 agent-days). If an agent finds a milestone is > 1.5× its estimate it must propose a split rather than stretch it (§11).
- Numbers (budgets, dates) are targets to be validated and re-baselined at gates; they are not promises.

## 2. Vision, principles, personas, non-goals

**Vision.** *Mission control for AI-assisted development on the Mac:* one calm, instant place that knows every agent working on every repository, tells you exactly when you are needed, takes you to the right window in one keystroke, and turns what agents produce into reviewed, reversible changes — without sending your work to anyone.

**Product principles**

- **Local-first, zero telemetry.** No accounts, no analytics, no cloud relays by default. Any network use is user-configured and visible. (INV-08)
- **Instant and nearly free.** Idle CPU ≈ 0, memory small, UI response < 100 ms. Performance is a feature with budgets enforced in CI. (INV-16)
- **Honest about state.** Live, stale, unknown and blind are different; the UI never guesses silently. (INV-15)
- **Reversible and safe.** Previews, confirmations, worktrees, undo; untrusted content is data, never instructions. (INV-11, INV-12)
- **Keyboard-first, accessible, localized.** Every action reachable without a mouse; VoiceOver-tested; 14 locales at GA, 24 later.
- **Open and extensible.** Declarative adapters, an open Agent Status Protocol, a local API, MCP, and plugins — the ecosystem carries the long tail.
- **Many front-ends, one brain.** Daemon is the source of truth; native app, Raycast, CLI, widgets and extensions are clients.

**Personas**

| Persona | Needs |
|---|---|
| *Parallel-agent developer* (primary) | Run 3–10 agents across repos/browsers/terminals; know which needs help; jump there; review results quickly. |
| *Solo builder* | Minimal setup, great defaults, notifications that matter, one-click apply of agent output. |
| *Team engineer* | Consistent attribution, CI/PR awareness, shared rules, managed deployment. |
| *Privacy-sensitive user* | Verifiable zero-egress behavior, minimal permissions, clear data inventory. |
| *Integrator / plugin author* | Stable local API, SDKs, adapter authoring tools. |

**Non-goals** (to keep the product coherent): not an AI chat client; not a cloud service; no scraping of conversation content for analytics; no auto-sending prompts or auto-merging code without explicit user action; no Electron.

## 3. Where we start: honest assessment of v0.2.0

**Strengths:** thoughtful macOS-native touches (occlusion-aware notifications, content-addressed charts, atomic ZIP drops), strict Rust lints (`unwrap`/`panic` denied), 7-locale i18n discipline, a working end-to-end pipeline (extension → native host → daemon → Raycast), a documented invariants list, and active release hygiene.

**Structural weaknesses** (all detailed in [M0](milestones/M0.md)):

- `macos.rs` (1,480 lines) mixes FFI, git, forge, notifications and editor logic with three unsafe styles; the crates cannot build on Linux, so there is no cheap CI.
- Daemon state is one `RwLock` struct; blocking OS/Git/network work runs under the write lock per 1.5 s poll; memory-only state grows unbounded and resets on restart; an unused bundled SQLite dependency hints at an abandoned persistence plan.
- Security posture contradicts docs: socket in `/tmp`, no peer auth, world-readable logs, PAT embedded in prompts, unverified binary download, ad-hoc signing that resets TCC permissions each update.
- Vendor knowledge is duplicated in five places; Chromium forks, Safari, many agents (Claude, ChatGPT, …) and all CLI/terminal agents are invisible; Google AI Mode works only on `.com`/`.fr`.
- The extension keeps state in MV3 service-worker memory, assumes a 6 s alarm that Chromium clamps to ≥ 30 s, and can mass-download historical ZIPs after SPA navigation.
- Tests: ~20 for 12 k lines; no PR CI; release workflow runs tests only on tag; docs and store claims have drifted from code.

## 4. Target architecture (v1.0)

```mermaid
flowchart TB
  subgraph Sensors
    EXT[Browser extensions<br/>Chromium/Firefox/Safari<br/>declarative adapters]
    PROC[Process & terminal sensors<br/>CLI agents, ASP, shell hooks]
    ED[Editor sensors<br/>AX, workspaces, companion ext]
    GIT[Git engine<br/>gix + FSEvents]
    FORGE[Forge providers<br/>GitHub GitLab ...]
  end
  subgraph Daemon[braidd — Rust, supervised actors]
    REG[Session registry + state machines]
    POL[Policy: notifications, rules]
    ART[Artifact pipeline<br/>capture inspect apply test]
    STORE[(SQLite WAL + CAS)]
    BUS[Event bus]
    API[Protocol v2 / Local API<br/>UDS, peer-auth, scopes]
  end
  subgraph Clients
    APP[ContextBraid.app<br/>menu bar, cockpit, settings, widgets]
    RAY[Raycast]
    CLI[braid CLI / MCP]
    PLG[Plugins]
  end
  EXT -->|native messaging host| API
  PROC --> API
  ED --> API
  GIT --> REG
  FORGE --> REG
  API <--> REG
  REG --> POL --> BUS
  ART --> STORE
  REG --> STORE
  BUS --> API
  API <--> APP
  API <--> RAY
  API <--> CLI
  API <--> PLG
```

**Component responsibilities**

| Component | Responsibility | Key milestones |
|---|---|---|
| `braid-model` / `braid-proto` | Domain types; schema-first protocol, generated TS/Swift | M1, M5–M7 |
| `braid-platform` | macOS (and fake) window/app/AX/notification/process services | M2, M60–M65 |
| `braid-store` | SQLite WAL, migrations, CAS blob store | M12–M13, M131 |
| `braid-daemon` | Actors, snapshot store, policy, rules, API server | M10–M11, M110, M178 |
| `braid-git` / forges | Watched git engine, forge abstraction, CI/PR | M66–M68, M73–M88 |
| `braid` CLI / `braid-host` | Scriptable front-end; thin native-messaging bridge | M19, M51 |
| Browser extension | Adapter runtime, state machine, capture, popup/options | M33–M52, M132 |
| ContextBraid.app | Menu bar, cockpit, palette, settings, permissions, widgets, notifications | M89–M120 |
| Raycast extension | Switcher/inbox/artifacts commands over the same API | M101–M108 |
| Artifact pipeline | Capture → inspect → apply in worktree → test → commit/PR → undo | M131–M160 |
| Automation & intelligence | Rules, shell integration, local analytics/ML, MCP, API | M177–M201 |
| Ecosystem | Plugins, signed adapter registry, sync, remote, managed deployment | M202–M216 |

**Data model (core):** `Workspace` (repo/worktree/project) ← `Session` (web/CLI/editor agent, stable id) ← `Turn` (metadata only) → `Artifact` (CAS blob, safety report, provenance) → `Commit/PR`. Content of conversations is never stored; titles/notes only when the user opts in.

**Security model:** per-user private run dir; peer-credential auth; role-scoped capabilities (extension < plugin < cli/app/raycast); Keychain for secrets; Developer ID + notarization + EdDSA-signed updates; adapters are data; plugins are out-of-process with declared capabilities; untrusted content is never executed.

## 5. Key decisions (each becomes an ADR in `docs/adr/`)

| # | Decision | Rationale | Where decided |
|---|---|---|---|
| D-01 | Keep daemon in Rust; macOS via `objc2` behind a `Platform` trait with a fake | Testable off-Mac; memory-safe; existing investment | M2 |
| D-02 | Schema-first protocol (Rust → JSON Schema → TS/Swift) | Eliminates drift already visible in Raycast types | M5–M6 |
| D-03 | Line-delimited JSON on UDS (debuggable) + length-prefixed only for native messaging | Simplicity; `socat`/`jq` debugging | M5 |
| D-04 | SQLite (WAL) for durable state; CAS directory for blobs | Tiny, robust, already a dependency; survives restarts | M12 |
| D-05 | Native SwiftUI/AppKit **thin client**; daemon remains separate supervised helper | Best permission/UX/a11y; daemon serves Raycast/CLI/extension independently | M89 |
| D-06 | Raycast stays a first-class client, not the product shell | Store/policy risk; not every user has Raycast | M89, M106 |
| D-07 | Declarative, data-only adapters with health checks; code hooks only by exception | Fast safe updates; store policy; community scale | M33 |
| D-08 | Distribute Developer ID–signed, notarized DMG + Homebrew cask (not Mac App Store) | Accessibility/native messaging needs; stable TCC identity | M21, M167 |
| D-09 | Zero telemetry; user-initiated, user-reviewed diagnostics only | Core promise; enforced by egress test | M16, M163 |
| D-10 | Drop Inbox via pluggable transports; short-lived scoped credentials; optional self-hosted E2E relay | PAT-in-prompt is unacceptable | M135–M138 |
| D-11 | Artifacts always applied in a separate worktree/branch by default | Reversibility; never touch dirty checkouts | M140 |
| D-12 | Local-only ML (Apple Foundation Models/MLX/llama.cpp), strictly opt-in | Privacy | M188 |
| D-13 | Plugins out-of-process (JSON-RPC/WASM) with capability manifests | Crash isolation and security | M202 |
| D-14 | Sustainability model (free core; optional offline-licensed extras or sponsorship) | Long-term funding without compromising values | M171 |
| D-15 | Windows/Linux conditional on a feasibility spike | Avoid speculative scope | M214 |

## 6. Quality bars

**Performance budgets (final targets; interim values recorded at M27/M32, certified at M164)**

| Metric | v0.2.0 (est.) | Target |
|---|---|---|
| Daemon idle CPU (50 repos, 20 tabs) | polling-driven, ~1–3 % | **< 0.3 %** |
| Daemon RSS | grows unbounded | **< 60 MB**, flat over 72 h |
| App RSS / idle CPU | n/a | **< 80 MB / < 0.3 %** |
| `dashboard.get` p99 | O(repos), blocking | **< 1 ms** (snapshot) |
| `sync_tabs` ack p99 | serialized behind dashboard | **< 5 ms** |
| State change → UI update p95 | ≤ 1.5 s (poll) | **< 100 ms** |
| Page state change → notification p95 | 1–12 s | **< 300 ms** (visible tab), **< 3 s** (background w/ network signal) |
| Cold start to usable (app) | n/a | **< 500 ms** |
| Content-script CPU while streaming | full-body observer | **≤ 1 % of one core** |
| Wakeups attributable to ContextBraid at idle | ≈ 7/s (notify helper) + polls | **< 1/s** |

**Reliability:** crash-free days ≥ 99.9 %; focus success ≥ 99 %; notification delivery ≥ 99.5 %; reconnect p95 < 3 s; all chaos scenarios self-heal (M28, M165).

**Security:** external audit with no unresolved critical/high (M162); entitlements minimal and documented; SBOM + provenance on every release (M4, M21).

**Accessibility:** WCAG 2.2 AA-equivalent on all UI; VoiceOver, keyboard, Reduce Motion/Transparency, Increase Contrast, no color-only meaning (M120).

**Localization:** 14 locales at GA (7 today + zh-TW, pt-BR, it, ru, nl, tr, pl), RTL and 10 more later (M122, M213); CI blocks incomplete catalogs.

**Privacy:** data inventory UI, delete-all, zero outbound by default (INV-08), PRIVACY.md accurate to code (M0, M163).

## 7. Phases and timeline

Throughput assumption: ~2.5 milestones/week across 4 parallel lanes with human review at gates. Dates are indicative and will be re-baselined at each gate.

| Phase | Name | Milestones | Count | Agent-days | Release | Window | Theme |
|---|---|---|---|---|---|---|---|
| 0 | Hardening | M0 | 1 | 20 | v0.3.0 | Dec 2026 – Jan 2027 | Fix every known bug, perf problem and unsafe pattern before building anything new. |
| A | Foundation | M1–M32 | 32 | 181 | v0.4 → v0.5 | Feb – Jun 2027 | Architecture, protocol v2, security, persistence, CI/CD, signing, test and perf infrastructure. |
| B | Perception | M33–M72 | 40 | 209 | v0.6 → v0.7 | Jun 2027 – Feb 2028 | Adapter SDK, many agents and browsers, terminal/CLI agents, editors, git engine, matching engine. |
| C | Forge & Git Intelligence | M73–M88 | 16 | 64 | v0.7 | Oct 2027 – Mar 2028 | GitHub/GitLab/others, CI + PR awareness, safe git operations, repo health. |
| D | Native App & Experience | M89–M130 | 42 | 164 | v0.8 → v0.9 | Dec 2027 – Aug 2028 | Native macOS shell, Raycast rebuild, notifications v2, onboarding, accessibility, localization, design system. |
| E | Artifacts & Flow | M131–M160 | 30 | 148 | v0.95 (rc) | Jun – Nov 2028 | Artifact pipeline, Drop Inbox 2.0, apply/review/test loop, context packs, fan-out, hand-off. |
| H | Launch to GA | M161–M176 | 16 | 64 | v1.0 GA | Oct 2028 – Jan 2029 | Audits, certification, distribution, docs, community, beta, migration, release. |
| F | Automation & Intelligence | M177–M201 | 25 | 106 | v1.1 → v1.3 | Feb – Aug 2029 | Rules engine, shell integration, analytics, on-device AI, MCP, local API. |
| G | Ecosystem & Platform | M202–M218 | 17 | 111 | v1.4 → v2.0 | Sep 2029 – 2030 | Plugins, adapter registry, sync, remote dev, managed deployment, platform expansion, LTS. |

**Total:** 219 milestones, ≈ 1067 agent-days of implementation (before review/gate overhead). **v1.0 GA = M175** (≈ Jan 2029); everything after is post-GA growth (v1.1–v2.0).

**Public releases along the way:** v0.2.1 (M0 hotfix) · v0.3.0 (M0 done) · v0.5 beta (M32) · v0.7 (B+C) · v0.9 beta (M130) · v0.95 rc (M160) · **v1.0 (M175)** · v1.3 (M201) · v2.0 (G).

### Phase 0 — Hardening

*Fix every known bug, perf problem and unsafe pattern before building anything new.* Target: **v0.3.0**, Dec 2026 – Jan 2027.

- [M0](milestones/M0.md) — Hardening (71 findings, 10 work packages)

### Phase A — Foundation

*Architecture, protocol v2, security, persistence, CI/CD, signing, test and perf infrastructure.* Target: **v0.4 → v0.5**, Feb – Jun 2027.

- [M1](milestones/M1.md) — Workspace restructure and crate boundaries (`ARCH`, L)
- [M2](milestones/M2.md) — Platform abstraction layer and fake platform (`ARCH`, L)
- [M3](milestones/M3.md) — Pull-request CI pipeline (`REL`, M)
- [M4](milestones/M4.md) — Supply-chain and secret-hygiene gates (`SEC`, M)
- [M5](milestones/M5.md) — IPC protocol v2 specification (`PROTO`, M)
- [M6](milestones/M6.md) — Schema-first types with generated TypeScript and Swift bindings (`PROTO`, L)
- [M7](milestones/M7.md) — Protocol v2 server implementation and v1 shim (`PROTO`, L)
- [M8](milestones/M8.md) — Subscription API with snapshot and delta streaming (`PROTO`, L)
- [M9](milestones/M9.md) — Transport security: private run directory, peer credentials, scoped capabilities (`SEC`, M)
- [M10](milestones/M10.md) — Actor-based daemon architecture with supervision (`ARCH`, XL)
- [M11](milestones/M11.md) — Immutable snapshot store and off-lock refresh pipeline (`PERF`, L)
- [M12](milestones/M12.md) — Persistence layer with SQLite and migrations (`ARCH`, L)
- [M13](milestones/M13.md) — Move durable state to the store and prune in-memory growth (`ARCH`, M)
- [M14](milestones/M14.md) — Configuration system v2 (`ARCH`, M)
- [M15](milestones/M15.md) — Structured logging and log hygiene (`OBS`, M)
- [M16](milestones/M16.md) — braid doctor and diagnostic bundle (`OBS`, M)
- [M17](milestones/M17.md) — Local metrics and internal tracing (`OBS`, M)
- [M18](milestones/M18.md) — Crash handling and self-recovery (`OBS`, M)
- [M19](milestones/M19.md) — braid command-line interface (`ARCH`, M)
- [M20](milestones/M20.md) — Installer 2.0 and uninstaller (`REL`, L)
- [M21](milestones/M21.md) — Developer ID signing, hardened runtime and notarization (`REL`, L)
- [M22](milestones/M22.md) — Auto-update with signature verification and channels (`REL`, L)
- [M23](milestones/M23.md) — Cross-component version handshake and compatibility matrix (`PROTO`, M)
- [M24](milestones/M24.md) — Deterministic test infrastructure (`TEST`, L)
- [M25](milestones/M25.md) — Property-based testing and fuzzing (`TEST`, M)
- [M26](milestones/M26.md) — Extension test harness with fixture corpus and mock AI sites (`TEST`, L)
- [M27](milestones/M27.md) — Performance benchmark suite and budget enforcement (`PERF`, M)
- [M28](milestones/M28.md) — Soak and chaos testing rig (`TEST`, M)
- [M29](milestones/M29.md) — Error taxonomy and user-facing error catalogue (`UX`, S)
- [M30](milestones/M30.md) — Developer experience and accurate AGENTS.md (`DOCS`, S)
- [M31](milestones/M31.md) — Release train, versioning and changelog policy (`REL`, S)
- [M32](milestones/M32.md) — Foundation gate review (v0.5) (`REL`, M)

### Phase B — Perception

*Adapter SDK, many agents and browsers, terminal/CLI agents, editors, git engine, matching engine.* Target: **v0.6 → v0.7**, Jun 2027 – Feb 2028.

- [M33](milestones/M33.md) — Adapter SDK design: declarative agent-site adapters (`SENSE`, L)
- [M34](milestones/M34.md) — Adapter runtime in the content script (`SENSE`, L)
- [M35](milestones/M35.md) — Single platform registry as source of truth (`ARCH`, M)
- [M36](milestones/M36.md) — Port existing adapters to the SDK with fixtures (`SENSE`, L)
- [M37](milestones/M37.md) — Adapter health checks and selector-rot detection (`SENSE`, M)
- [M38](milestones/M38.md) — Agent status state machine v2 (`SENSE`, M)
- [M39](milestones/M39.md) — SPA navigation and conversation identity (`SENSE`, M)
- [M40](milestones/M40.md) — Streaming-aware turn tracking (`SENSE`, M)
- [M41](milestones/M41.md) — Adapters wave 1: Claude and ChatGPT (`SENSE`, M)
- [M42](milestones/M42.md) — Adapters wave 2: Perplexity, Mistral Le Chat, Grok, Microsoft Copilot (`SENSE`, M)
- [M43](milestones/M43.md) — Adapters wave 3: web coding agents (`SENSE`, L)
- [M44](milestones/M44.md) — Locale-agnostic Google AI Mode coverage (`SENSE`, S)
- [M45](milestones/M45.md) — Optional host permissions and per-site consent UX (`SEC`, M)
- [M46](milestones/M46.md) — Browser identity and profile awareness (`SENSE`, M)
- [M47](milestones/M47.md) — Native messaging manifests for all supported browsers (`OS`, S)
- [M48](milestones/M48.md) — Safari Web Extension (`SENSE`, XL)
- [M49](milestones/M49.md) — Firefox MV3 parity and long-term support (`SENSE`, M)
- [M50](milestones/M50.md) — Extension service-worker resilience (`SENSE`, L)
- [M51](milestones/M51.md) — Extension-to-host protocol v2 adoption (`PROTO`, M)
- [M52](milestones/M52.md) — Extension popup and options page (`SENSE`, M)
- [M53](milestones/M53.md) — Process-based agent detection foundation (`OS`, L)
- [M54](milestones/M54.md) — Agent Status Protocol (ASP): an open, tiny reporting protocol (`PROTO`, M)
- [M55](milestones/M55.md) — Claude Code integration via hooks (`OS`, M)
- [M56](milestones/M56.md) — Other CLI agents: Codex CLI, Gemini CLI, aider, goose, opencode (`OS`, M)
- [M57](milestones/M57.md) — Terminal app focus integration and multiplexer awareness (`OS`, L)
- [M58](milestones/M58.md) — Editor-embedded agents and ACP-style integrations (`OS`, M)
- [M59](milestones/M59.md) — Editor registry and discovery (`OS`, M)
- [M60](milestones/M60.md) — Window discovery and permission manager (`OS`, M)
- [M61](milestones/M61.md) — Reliable app and window focus on current macOS (`OS`, M)
- [M62](milestones/M62.md) — VS Code-family window discovery rewrite and workspace mapping (`OS`, M)
- [M63](milestones/M63.md) — JetBrains, Xcode and additional native editors (`OS`, M)
- [M64](milestones/M64.md) — Terminal-based editors detection (Neovim, Helix, Vim, Emacs) (`OS`, S)
- [M65](milestones/M65.md) — Spaces, displays and window geometry model (`OS`, M)
- [M66](milestones/M66.md) — Repository discovery engine (`GIT`, L)
- [M67](milestones/M67.md) — Git engine on gix with watchers (`GIT`, L)
- [M68](milestones/M68.md) — Git worktrees as first-class workspaces (`GIT`, M)
- [M69](milestones/M69.md) — Matching engine v2: signals, scoring, confidence and explanations (`SENSE`, L)
- [M70](milestones/M70.md) — User corrections and local learning (`SENSE`, M)
- [M71](milestones/M71.md) — Workspace groups and projects (`GIT`, M)
- [M72](milestones/M72.md) — Session identity model and lifecycle (`ARCH`, L)

### Phase C — Forge & Git Intelligence

*GitHub/GitLab/others, CI + PR awareness, safe git operations, repo health.* Target: **v0.7**, Oct 2027 – Mar 2028.

- [M73](milestones/M73.md) — Forge abstraction and async GitHub client (`GIT`, L)
- [M74](milestones/M74.md) — Credential vault and authentication flows (`SEC`, M)
- [M75](milestones/M75.md) — Branch-level CI status (`GIT`, M)
- [M76](milestones/M76.md) — Pull-request awareness (`GIT`, M)
- [M77](milestones/M77.md) — Merged-PR receipts v2 (`GIT`, S)
- [M78](milestones/M78.md) — GitLab provider (`GIT`, M)
- [M79](milestones/M79.md) — Bitbucket, Gitea/Forgejo and Azure DevOps providers (`GIT`, L)
- [M80](milestones/M80.md) — Issue and ticket linking (`GIT`, M)
- [M81](milestones/M81.md) — Workflow-run monitor and CI notifications (`GIT`, M)
- [M82](milestones/M82.md) — Safe git operations from the cockpit (`GIT`, M)
- [M83](milestones/M83.md) — Diff service (`GIT`, M)
- [M84](milestones/M84.md) — Commit and PR drafting helpers (`GIT`, S)
- [M85](milestones/M85.md) — Repository health signals and local secret scanning (`SEC`, M)
- [M86](milestones/M86.md) — Monorepo awareness (`GIT`, M)
- [M87](milestones/M87.md) — Submodules and nested repositories (`GIT`, S)
- [M88](milestones/M88.md) — Offline and degraded-mode behaviour (`UX`, S)

### Phase D — Native App & Experience

*Native macOS shell, Raycast rebuild, notifications v2, onboarding, accessibility, localization, design system.* Target: **v0.8 → v0.9**, Dec 2027 – Aug 2028.

- [M89](milestones/M89.md) — ADR: native app architecture and design principles (`UX`, S)
- [M90](milestones/M90.md) — Xcode project scaffold, Swift client and protocol bindings (`UX`, L)
- [M91](milestones/M91.md) — Login item lifecycle and daemon supervision via SMAppService (`REL`, M)
- [M92](milestones/M92.md) — Menu bar app (`UX`, L)
- [M93](milestones/M93.md) — Popover cockpit (`UX`, L)
- [M94](milestones/M94.md) — Global command palette and switcher (`UX`, M)
- [M95](milestones/M95.md) — Session detail view (`UX`, M)
- [M96](milestones/M96.md) — Settings window (`UX`, L)
- [M97](milestones/M97.md) — Permissions center (`UX`, M)
- [M98](milestones/M98.md) — Global hotkeys and shortcut customization (`UX`, S)
- [M99](milestones/M99.md) — URL scheme and App Intents (`PLAT`, M)
- [M100](milestones/M100.md) — Spotlight indexing and Quick Look (`UX`, S)
- [M101](milestones/M101.md) — Raycast: componentization and shared TypeScript client (`UX`, L)
- [M102](milestones/M102.md) — Raycast: streaming data, optimistic actions and offline states (`UX`, M)
- [M103](milestones/M103.md) — Raycast: setup wizard command (`UX`, M)
- [M104](milestones/M104.md) — Raycast: list and detail design refresh (`UX`, M)
- [M105](milestones/M105.md) — Raycast: new commands (switcher, inbox, pin, sessions) (`UX`, M)
- [M106](milestones/M106.md) — Raycast: Store compliance and binary distribution (`REL`, S)
- [M107](milestones/M107.md) — Raycast: menu bar parity and native push (`UX`, S)
- [M108](milestones/M108.md) — Preferences consolidation and daemon-owned settings (`ARCH`, S)
- [M109](milestones/M109.md) — Graphics service: charts and sparklines (`UX`, M)
- [M110](milestones/M110.md) — Notification engine v2: policy rules (`NOTIF`, L)
- [M111](milestones/M111.md) — Notification delivery through the native app (`NOTIF`, M)
- [M112](milestones/M112.md) — Notification content, grouping and imagery (`NOTIF`, M)
- [M113](milestones/M113.md) — Notification actions (`NOTIF`, M)
- [M114](milestones/M114.md) — Sound design and playback (`NOTIF`, S)
- [M115](milestones/M115.md) — Notification lifecycle management (`NOTIF`, S)
- [M116](milestones/M116.md) — Attention model: agent inbox (`NOTIF`, M)
- [M117](milestones/M117.md) — Badges, Focus filters and Control Center controls (`UX`, S)
- [M118](milestones/M118.md) — Widgets (`UX`, M)
- [M119](milestones/M119.md) — Native onboarding (`UX`, M)
- [M120](milestones/M120.md) — Accessibility (`UX`, M)
- [M121](milestones/M121.md) — Localization pipeline unification (`I18N`, M)
- [M122](milestones/M122.md) — Locale wave 1: zh-TW, pt-BR, it, ru, nl, tr, pl (`I18N`, M)
- [M123](milestones/M123.md) — Visual design system and brand (`UX`, M)
- [M124](milestones/M124.md) — Motion, feedback and perceived performance (`UX`, S)
- [M125](milestones/M125.md) — Empty, error and permission-denied states catalogue (`UX`, S)
- [M126](milestones/M126.md) — In-app feedback and diagnostics attachment (`DOCS`, S)
- [M127](milestones/M127.md) — Keyboard UX and cheat sheet (`UX`, S)
- [M128](milestones/M128.md) — UI performance and resource budgets enforcement (`PERF`, S)
- [M129](milestones/M129.md) — Usability study and fix pass (`UX`, M)
- [M130](milestones/M130.md) — Native app gate (v0.9) (`REL`, M)

### Phase E — Artifacts & Flow

*Artifact pipeline, Drop Inbox 2.0, apply/review/test loop, context packs, fan-out, hand-off.* Target: **v0.95 (rc)**, Jun – Nov 2028.

- [M131](milestones/M131.md) — Artifact model and content-addressed store (`ART`, L)
- [M132](milestones/M132.md) — Unified artifact capture from browsers (`ART`, L)
- [M133](milestones/M133.md) — Download manager reliability (`ART`, M)
- [M134](milestones/M134.md) — Archive inspection and safety analysis (`SEC`, M)
- [M135](milestones/M135.md) — Drop Inbox 2.0: transport abstraction (`ART`, L)
- [M136](milestones/M136.md) — Drop Inbox authentication hardening (`SEC`, M)
- [M137](milestones/M137.md) — Drop prompt generator v2 (`ART`, S)
- [M138](milestones/M138.md) — Optional self-hosted Drop Relay (`ART`, L)
- [M139](milestones/M139.md) — Artifact inbox UI (`UX`, M)
- [M140](milestones/M140.md) — Apply artifact into an isolated worktree (`ART`, L)
- [M141](milestones/M141.md) — Patch and code-block application from agent responses (`ART`, L)
- [M142](milestones/M142.md) — Review and test loop (`ART`, M)
- [M143](milestones/M143.md) — Commit and pull request from an artifact (`ART`, M)
- [M144](milestones/M144.md) — Undo and provenance ledger (`ART`, M)
- [M145](milestones/M145.md) — Context pack builder (`ART`, L)
- [M146](milestones/M146.md) — Deliver context to the agent tab (`SENSE`, L)
- [M147](milestones/M147.md) — Repo snapshot export (`ART`, M)
- [M148](milestones/M148.md) — Response parsing and Apply last response (`ART`, M)
- [M149](milestones/M149.md) — Prompt library and snippets (`ART`, S)
- [M150](milestones/M150.md) — Agent hand-off and conversation export (`ART`, M)
- [M151](milestones/M151.md) — Fan-out prompting and comparison (`ART`, M)
- [M152](milestones/M152.md) — Session notes and bookmarks (`UX`, S)
- [M153](milestones/M153.md) — CLI-agent artifacts unification (`ART`, M)
- [M154](milestones/M154.md) — Disposable verification sandboxes (`SEC`, L)
- [M155](milestones/M155.md) — Large artifact performance and streaming (`PERF`, M)
- [M156](milestones/M156.md) — Retention, cleanup and storage dashboard (`UX`, S)
- [M157](milestones/M157.md) — Drop compatibility suite for real agent sandboxes (`TEST`, M)
- [M158](milestones/M158.md) — Artifact pipeline security review (`SEC`, M)
- [M159](milestones/M159.md) — Review queue (`UX`, M)
- [M160](milestones/M160.md) — Artifacts and Flow gate (v0.95) (`REL`, M)

### Phase H — Launch to GA

*Audits, certification, distribution, docs, community, beta, migration, release.* Target: **v1.0 GA**, Oct 2028 – Jan 2029.

- [M161](milestones/M161.md) — Threat model refresh and audit preparation (`SEC`, M)
- [M162](milestones/M162.md) — External security audit and remediation (`SEC`, L)
- [M163](milestones/M163.md) — Privacy audit and disclosures (`SEC`, M)
- [M164](milestones/M164.md) — Performance certification (`PERF`, M)
- [M165](milestones/M165.md) — Reliability SLOs and self-healing (`OBS`, M)
- [M166](milestones/M166.md) — Compatibility certification matrix (`TEST`, M)
- [M167](milestones/M167.md) — Distribution channels (`REL`, M)
- [M168](milestones/M168.md) — Documentation site (`DOCS`, M)
- [M169](milestones/M169.md) — Support and community infrastructure (`DOCS`, S)
- [M170](milestones/M170.md) — Website and marketing assets (`DOCS`, M)
- [M171](milestones/M171.md) — Sustainability and licensing decision (`DOCS`, S)
- [M172](milestones/M172.md) — Public beta program (`REL`, M)
- [M173](milestones/M173.md) — Migration and upgrade testing (`TEST`, M)
- [M174](milestones/M174.md) — Release candidate hardening (`TEST`, M)
- [M175](milestones/M175.md) — v1.0 General Availability (`REL`, M)
- [M176](milestones/M176.md) — Post-GA stabilization sprint (`REL`, M)

### Phase F — Automation & Intelligence

*Rules engine, shell integration, analytics, on-device AI, MCP, local API.* Target: **v1.1 → v1.3**, Feb – Aug 2029.

- [M177](milestones/M177.md) — Event bus and event catalogue (`AUTO`, M)
- [M178](milestones/M178.md) — Rules engine core (`AUTO`, L)
- [M179](milestones/M179.md) — Built-in action library (`AUTO`, M)
- [M180](milestones/M180.md) — Action sandboxing and permission prompts (`SEC`, M)
- [M181](milestones/M181.md) — Rules UI and template gallery (`UX`, L)
- [M182](milestones/M182.md) — CI-failure to agent loop (`AUTO`, M)
- [M183](milestones/M183.md) — Time, Focus and calendar-aware automation (`AUTO`, M)
- [M184](milestones/M184.md) — Shell integration and command completion tracking (`OS`, M)
- [M185](milestones/M185.md) — Session analytics store and privacy controls (`INTEL`, M)
- [M186](milestones/M186.md) — Insights dashboard and weekly digest (`INTEL`, M)
- [M187](milestones/M187.md) — Outcome-linked agent comparison (`INTEL`, M)
- [M188](milestones/M188.md) — On-device summarization (`INTEL`, L)
- [M189](milestones/M189.md) — Semantic search over sessions and artifacts (`INTEL`, M)
- [M190](milestones/M190.md) — Embedding signal for matching (`SENSE`, S)
- [M191](milestones/M191.md) — Stuck-agent and anomaly detection (`INTEL`, M)
- [M192](milestones/M192.md) — Proactive suggestions with fatigue controls (`INTEL`, M)
- [M193](milestones/M193.md) — Usage-limit and rate-limit awareness (`SENSE`, S)
- [M194](milestones/M194.md) — Standup and changelog generator (`INTEL`, S)
- [M195](milestones/M195.md) — Agent provenance ledger (`ART`, S)
- [M196](milestones/M196.md) — MCP server (`PLAT`, L)
- [M197](milestones/M197.md) — MCP client bridge for rules (`AUTO`, M)
- [M198](milestones/M198.md) — Local API with OpenAPI and generated SDKs (`PLAT`, M)
- [M199](milestones/M199.md) — Event streaming interface (`PLAT`, S)
- [M200](milestones/M200.md) — Raycast AI and Apple Intelligence integrations (`PLAT`, M)
- [M201](milestones/M201.md) — Automation and intelligence gate (v1.3) (`REL`, M)

### Phase G — Ecosystem & Platform

*Plugins, adapter registry, sync, remote dev, managed deployment, platform expansion, LTS.* Target: **v1.4 → v2.0**, Sep 2029 – 2030.

- [M202](milestones/M202.md) — Plugin architecture (`PLAT`, XL)
- [M203](milestones/M203.md) — Plugin SDK, templates and developer mode (`PLAT`, M)
- [M204](milestones/M204.md) — Signed adapter and plugin registry (`PLAT`, L)
- [M205](milestones/M205.md) — Community adapter program (`PLAT`, M)
- [M206](milestones/M206.md) — Themes, icon packs and glyph customization (`UX`, S)
- [M207](milestones/M207.md) — Multi-Mac sync over the local network (`PLAT`, L)
- [M208](milestones/M208.md) — Optional iCloud settings sync (`PLAT`, M)
- [M209](milestones/M209.md) — Remote hosts and SSH-forwarded agents (`OS`, L)
- [M210](milestones/M210.md) — Dev containers, Codespaces and remote editor workspaces (`OS`, M)
- [M211](milestones/M211.md) — iOS and iPadOS companion (read-only) (`PLAT`, XL)
- [M212](milestones/M212.md) — Managed deployment and enterprise readiness (`PLAT`, L)
- [M213](milestones/M213.md) — Localization wave 2 and community translations (`I18N`, M)
- [M214](milestones/M214.md) — Platform feasibility: Linux and Windows spikes (`PLAT`, M)
- [M215](milestones/M215.md) — Windows and Linux alpha (conditional) (`PLAT`, XL)
- [M216](milestones/M216.md) — Long-term maintenance and LTS (`REL`, S)
- [M217](milestones/M217.md) — Architecture review and technical-debt reset (`ARCH`, M)
- [M218](milestones/M218.md) — Roadmap re-baseline and next horizon planning (`DOCS`, S)

## 8. Lanes, critical path and capacity

Work is split into four lanes so agents rarely collide in the same files:

| Lane | Tracks | Milestones |
|---|---|---|
| Rust core | ARCH, ART, AUTO, GIT, HARD, INTEL, NOTIF, OBS, PERF, PROTO, SEC | 98 |
| Sensing & web | OS, SENSE | 37 |
| Native & UX | I18N, UX | 37 |
| Release, quality & docs | DOCS, PLAT, REL, TEST | 46 |

**Critical path** (longest dependency chain by estimated effort, ≈ 222 agent-days): M1 → M5 → M6 → M7 → M10 → M12 → M14 → M19 → M20 → M21 → M22 → M23 → M32 → M89 → M90 → M92 → M93 → M139 → M140 → M142 → M154 → M158 → M160 → M161 → M162 → M174 → M175 → M176 → M177 → M178 → M179 → M180 → M202 → M204 → M205 → M216

Items on the critical path get the strongest reviewers and are never deprioritized for off-path work. Everything else can float to fill lane capacity. Gates (M32, M130, M160, M174, M201) are synchronization points where all lanes converge.

**Parallelization rules:** (1) two milestones may run concurrently if neither depends on the other and they do not both own the same crate/package root (ownership noted in each file's *Likely files*); (2) protocol/schema changes (M5–M7, M23) are serialized; (3) only one milestone at a time may change `perf/budgets.toml`; (4) after M1, `Cargo.toml` workspace edits require a coordinator PR.

## 9. Milestone index

| ID | Title | Track | Effort | Depends on | Phase |
|---|---|---|---|---|---|
| [M0](milestones/M0.md) | Hardening | HARD | XL | — | 0 |
| [M1](milestones/M1.md) | Workspace restructure and crate boundaries | ARCH | L | — | A |
| [M2](milestones/M2.md) | Platform abstraction layer and fake platform | ARCH | L | M1 | A |
| [M3](milestones/M3.md) | Pull-request CI pipeline | REL | M | M1 | A |
| [M4](milestones/M4.md) | Supply-chain and secret-hygiene gates | SEC | M | M3 | A |
| [M5](milestones/M5.md) | IPC protocol v2 specification | PROTO | M | M1 | A |
| [M6](milestones/M6.md) | Schema-first types with generated TypeScript and Swift bindings | PROTO | L | M5 | A |
| [M7](milestones/M7.md) | Protocol v2 server implementation and v1 shim | PROTO | L | M5, M6, M2 | A |
| [M8](milestones/M8.md) | Subscription API with snapshot and delta streaming | PROTO | L | M7 | A |
| [M9](milestones/M9.md) | Transport security: private run directory, peer credentials, scoped capabilities | SEC | M | M7 | A |
| [M10](milestones/M10.md) | Actor-based daemon architecture with supervision | ARCH | XL | M2, M7 | A |
| [M11](milestones/M11.md) | Immutable snapshot store and off-lock refresh pipeline | PERF | L | M10 | A |
| [M12](milestones/M12.md) | Persistence layer with SQLite and migrations | ARCH | L | M10 | A |
| [M13](milestones/M13.md) | Move durable state to the store and prune in-memory growth | ARCH | M | M12, M10 | A |
| [M14](milestones/M14.md) | Configuration system v2 | ARCH | M | M12 | A |
| [M15](milestones/M15.md) | Structured logging and log hygiene | OBS | M | M10 | A |
| [M16](milestones/M16.md) | braid doctor and diagnostic bundle | OBS | M | M9, M15 | A |
| [M17](milestones/M17.md) | Local metrics and internal tracing | OBS | M | M10, M15 | A |
| [M18](milestones/M18.md) | Crash handling and self-recovery | OBS | M | M15, M12 | A |
| [M19](milestones/M19.md) | braid command-line interface | ARCH | M | M7, M14 | A |
| [M20](milestones/M20.md) | Installer 2.0 and uninstaller | REL | L | M19, M9 | A |
| [M21](milestones/M21.md) | Developer ID signing, hardened runtime and notarization | REL | L | M3, M20 | A |
| [M22](milestones/M22.md) | Auto-update with signature verification and channels | REL | L | M21 | A |
| [M23](milestones/M23.md) | Cross-component version handshake and compatibility matrix | PROTO | M | M7, M22 | A |
| [M24](milestones/M24.md) | Deterministic test infrastructure | TEST | L | M2, M10 | A |
| [M25](milestones/M25.md) | Property-based testing and fuzzing | TEST | M | M24, M7 | A |
| [M26](milestones/M26.md) | Extension test harness with fixture corpus and mock AI sites | TEST | L | M24 | A |
| [M27](milestones/M27.md) | Performance benchmark suite and budget enforcement | PERF | M | M11, M17, M24 | A |
| [M28](milestones/M28.md) | Soak and chaos testing rig | TEST | M | M24, M13, M27 | A |
| [M29](milestones/M29.md) | Error taxonomy and user-facing error catalogue | UX | S | M5, M15 | A |
| [M30](milestones/M30.md) | Developer experience and accurate AGENTS.md | DOCS | S | M3 | A |
| [M31](milestones/M31.md) | Release train, versioning and changelog policy | REL | S | M3, M21 | A |
| [M32](milestones/M32.md) | Foundation gate review (v0.5) | REL | M | M8…M31 (22) | A |
| [M33](milestones/M33.md) | Adapter SDK design: declarative agent-site adapters | SENSE | L | M6, M26 | B |
| [M34](milestones/M34.md) | Adapter runtime in the content script | SENSE | L | M33 | B |
| [M35](milestones/M35.md) | Single platform registry as source of truth | ARCH | M | M33, M6 | B |
| [M36](milestones/M36.md) | Port existing adapters to the SDK with fixtures | SENSE | L | M34, M35, M26 | B |
| [M37](milestones/M37.md) | Adapter health checks and selector-rot detection | SENSE | M | M36 | B |
| [M38](milestones/M38.md) | Agent status state machine v2 | SENSE | M | M34, M36 | B |
| [M39](milestones/M39.md) | SPA navigation and conversation identity | SENSE | M | M34 | B |
| [M40](milestones/M40.md) | Streaming-aware turn tracking | SENSE | M | M34, M38 | B |
| [M41](milestones/M41.md) | Adapters wave 1: Claude and ChatGPT | SENSE | M | M36, M37 | B |
| [M42](milestones/M42.md) | Adapters wave 2: Perplexity, Mistral Le Chat, Grok, Microsoft Copilot | SENSE | M | M41 | B |
| [M43](milestones/M43.md) | Adapters wave 3: web coding agents | SENSE | L | M41 | B |
| [M44](milestones/M44.md) | Locale-agnostic Google AI Mode coverage | SENSE | S | M35, M36 | B |
| [M45](milestones/M45.md) | Optional host permissions and per-site consent UX | SEC | M | M35, M6 | B |
| [M46](milestones/M46.md) | Browser identity and profile awareness | SENSE | M | M35, M9 | B |
| [M47](milestones/M47.md) | Native messaging manifests for all supported browsers | OS | S | M46, M20 | B |
| [M48](milestones/M48.md) | Safari Web Extension | SENSE | XL | M45, M46, M36, M47 | B |
| [M49](milestones/M49.md) | Firefox MV3 parity and long-term support | SENSE | M | M45, M26 | B |
| [M50](milestones/M50.md) | Extension service-worker resilience | SENSE | L | M26, M45 | B |
| [M51](milestones/M51.md) | Extension-to-host protocol v2 adoption | PROTO | M | M7, M50, M46 | B |
| [M52](milestones/M52.md) | Extension popup and options page | SENSE | M | M45, M50, M37 | B |
| [M53](milestones/M53.md) | Process-based agent detection foundation | OS | L | M2, M10 | B |
| [M54](milestones/M54.md) | Agent Status Protocol (ASP): an open, tiny reporting protocol | PROTO | M | M7, M53 | B |
| [M55](milestones/M55.md) | Claude Code integration via hooks | OS | M | M54 | B |
| [M56](milestones/M56.md) | Other CLI agents: Codex CLI, Gemini CLI, aider, goose, opencode | OS | M | M54, M55 | B |
| [M57](milestones/M57.md) | Terminal app focus integration and multiplexer awareness | OS | L | M53 | B |
| [M58](milestones/M58.md) | Editor-embedded agents and ACP-style integrations | OS | M | M54 | B |
| [M59](milestones/M59.md) | Editor registry and discovery | OS | M | M35, M2 | B |
| [M60](milestones/M60.md) | Window discovery and permission manager | OS | M | M2, M11 | B |
| [M61](milestones/M61.md) | Reliable app and window focus on current macOS | OS | M | M60, M46 | B |
| [M62](milestones/M62.md) | VS Code-family window discovery rewrite and workspace mapping | OS | M | M59, M60 | B |
| [M63](milestones/M63.md) | JetBrains, Xcode and additional native editors | OS | M | M59, M62 | B |
| [M64](milestones/M64.md) | Terminal-based editors detection (Neovim, Helix, Vim, Emacs) | OS | S | M53, M57, M59 | B |
| [M65](milestones/M65.md) | Spaces, displays and window geometry model | OS | M | M60, M61 | B |
| [M66](milestones/M66.md) | Repository discovery engine | GIT | L | M2, M12, M14 | B |
| [M67](milestones/M67.md) | Git engine on gix with watchers | GIT | L | M66, M11 | B |
| [M68](milestones/M68.md) | Git worktrees as first-class workspaces | GIT | M | M67, M66 | B |
| [M69](milestones/M69.md) | Matching engine v2: signals, scoring, confidence and explanations | SENSE | L | M66, M13, M36 | B |
| [M70](milestones/M70.md) | User corrections and local learning | SENSE | M | M69, M12 | B |
| [M71](milestones/M71.md) | Workspace groups and projects | GIT | M | M66, M70 | B |
| [M72](milestones/M72.md) | Session identity model and lifecycle | ARCH | L | M69, M13, M54, M40 | B |
| [M73](milestones/M73.md) | Forge abstraction and async GitHub client | GIT | L | M67, M12 | C |
| [M74](milestones/M74.md) | Credential vault and authentication flows | SEC | M | M73 | C |
| [M75](milestones/M75.md) | Branch-level CI status | GIT | M | M73, M67 | C |
| [M76](milestones/M76.md) | Pull-request awareness | GIT | M | M73, M75 | C |
| [M77](milestones/M77.md) | Merged-PR receipts v2 | GIT | S | M73 | C |
| [M78](milestones/M78.md) | GitLab provider | GIT | M | M73, M74 | C |
| [M79](milestones/M79.md) | Bitbucket, Gitea/Forgejo and Azure DevOps providers | GIT | L | M78 | C |
| [M80](milestones/M80.md) | Issue and ticket linking | GIT | M | M76, M69 | C |
| [M81](milestones/M81.md) | Workflow-run monitor and CI notifications | GIT | M | M75 | C |
| [M82](milestones/M82.md) | Safe git operations from the cockpit | GIT | M | M67, M68 | C |
| [M83](milestones/M83.md) | Diff service | GIT | M | M67 | C |
| [M84](milestones/M84.md) | Commit and PR drafting helpers | GIT | S | M83, M80 | C |
| [M85](milestones/M85.md) | Repository health signals and local secret scanning | SEC | M | M67, M83 | C |
| [M86](milestones/M86.md) | Monorepo awareness | GIT | M | M67, M71 | C |
| [M87](milestones/M87.md) | Submodules and nested repositories | GIT | S | M67, M66 | C |
| [M88](milestones/M88.md) | Offline and degraded-mode behaviour | UX | S | M73, M74, M75 | C |
| [M89](milestones/M89.md) | ADR: native app architecture and design principles | UX | S | M32 | D |
| [M90](milestones/M90.md) | Xcode project scaffold, Swift client and protocol bindings | UX | L | M89, M6, M9 | D |
| [M91](milestones/M91.md) | Login item lifecycle and daemon supervision via SMAppService | REL | M | M90, M21 | D |
| [M92](milestones/M92.md) | Menu bar app | UX | L | M90, M8 | D |
| [M93](milestones/M93.md) | Popover cockpit | UX | L | M92, M69, M72 | D |
| [M94](milestones/M94.md) | Global command palette and switcher | UX | M | M93 | D |
| [M95](milestones/M95.md) | Session detail view | UX | M | M93, M72 | D |
| [M96](milestones/M96.md) | Settings window | UX | L | M90, M14 | D |
| [M97](milestones/M97.md) | Permissions center | UX | M | M60, M96 | D |
| [M98](milestones/M98.md) | Global hotkeys and shortcut customization | UX | S | M90, M96 | D |
| [M99](milestones/M99.md) | URL scheme and App Intents | PLAT | M | M90, M72 | D |
| [M100](milestones/M100.md) | Spotlight indexing and Quick Look | UX | S | M99 | D |
| [M101](milestones/M101.md) | Raycast: componentization and shared TypeScript client | UX | L | M6, M24 | D |
| [M102](milestones/M102.md) | Raycast: streaming data, optimistic actions and offline states | UX | M | M8, M101 | D |
| [M103](milestones/M103.md) | Raycast: setup wizard command | UX | M | M102, M16, M45 | D |
| [M104](milestones/M104.md) | Raycast: list and detail design refresh | UX | M | M101 | D |
| [M105](milestones/M105.md) | Raycast: new commands (switcher, inbox, pin, sessions) | UX | M | M102, M70 | D |
| [M106](milestones/M106.md) | Raycast: Store compliance and binary distribution | REL | S | M22, M101 | D |
| [M107](milestones/M107.md) | Raycast: menu bar parity and native push | UX | S | M92, M102 | D |
| [M108](milestones/M108.md) | Preferences consolidation and daemon-owned settings | ARCH | S | M14, M102 | D |
| [M109](milestones/M109.md) | Graphics service: charts and sparklines | UX | M | M2, M66 | D |
| [M110](milestones/M110.md) | Notification engine v2: policy rules | NOTIF | L | M72, M13, M96 | D |
| [M111](milestones/M111.md) | Notification delivery through the native app | NOTIF | M | M110, M91 | D |
| [M112](milestones/M112.md) | Notification content, grouping and imagery | NOTIF | M | M111, M72 | D |
| [M113](milestones/M113.md) | Notification actions | NOTIF | M | M111, M95 | D |
| [M114](milestones/M114.md) | Sound design and playback | NOTIF | S | M110, M111 | D |
| [M115](milestones/M115.md) | Notification lifecycle management | NOTIF | S | M111, M72 | D |
| [M116](milestones/M116.md) | Attention model: agent inbox | NOTIF | M | M110, M93 | D |
| [M117](milestones/M117.md) | Badges, Focus filters and Control Center controls | UX | S | M116, M92 | D |
| [M118](milestones/M118.md) | Widgets | UX | M | M116, M90 | D |
| [M119](milestones/M119.md) | Native onboarding | UX | M | M97, M103, M96, M52 | D |
| [M120](milestones/M120.md) | Accessibility | UX | M | M93, M92, M96 | D |
| [M121](milestones/M121.md) | Localization pipeline unification | I18N | M | M29, M90 | D |
| [M122](milestones/M122.md) | Locale wave 1: zh-TW, pt-BR, it, ru, nl, tr, pl | I18N | M | M121 | D |
| [M123](milestones/M123.md) | Visual design system and brand | UX | M | M89 | D |
| [M124](milestones/M124.md) | Motion, feedback and perceived performance | UX | S | M93, M123 | D |
| [M125](milestones/M125.md) | Empty, error and permission-denied states catalogue | UX | S | M29, M93, M97 | D |
| [M126](milestones/M126.md) | In-app feedback and diagnostics attachment | DOCS | S | M16, M96 | D |
| [M127](milestones/M127.md) | Keyboard UX and cheat sheet | UX | S | M93, M98 | D |
| [M128](milestones/M128.md) | UI performance and resource budgets enforcement | PERF | S | M93, M92, M27 | D |
| [M129](milestones/M129.md) | Usability study and fix pass | UX | M | M119, M93, M125 | D |
| [M130](milestones/M130.md) | Native app gate (v0.9) | REL | M | M92…M129 (38) | D |
| [M131](milestones/M131.md) | Artifact model and content-addressed store | ART | L | M12, M72 | E |
| [M132](milestones/M132.md) | Unified artifact capture from browsers | ART | L | M131, M36, M39 | E |
| [M133](milestones/M133.md) | Download manager reliability | ART | M | M132 | E |
| [M134](milestones/M134.md) | Archive inspection and safety analysis | SEC | M | M131 | E |
| [M135](milestones/M135.md) | Drop Inbox 2.0: transport abstraction | ART | L | M133, M74 | E |
| [M136](milestones/M136.md) | Drop Inbox authentication hardening | SEC | M | M135, M74 | E |
| [M137](milestones/M137.md) | Drop prompt generator v2 | ART | S | M136, M36 | E |
| [M138](milestones/M138.md) | Optional self-hosted Drop Relay | ART | L | M136, M135 | E |
| [M139](milestones/M139.md) | Artifact inbox UI | UX | M | M131, M134, M93 | E |
| [M140](milestones/M140.md) | Apply artifact into an isolated worktree | ART | L | M139, M68, M83, M85 | E |
| [M141](milestones/M141.md) | Patch and code-block application from agent responses | ART | L | M140 | E |
| [M142](milestones/M142.md) | Review and test loop | ART | M | M140 | E |
| [M143](milestones/M143.md) | Commit and pull request from an artifact | ART | M | M142, M84, M76 | E |
| [M144](milestones/M144.md) | Undo and provenance ledger | ART | M | M140, M12 | E |
| [M145](milestones/M145.md) | Context pack builder | ART | L | M83, M86, M75, M69 | E |
| [M146](milestones/M146.md) | Deliver context to the agent tab | SENSE | L | M145, M36, M52 | E |
| [M147](milestones/M147.md) | Repo snapshot export | ART | M | M145, M134 | E |
| [M148](milestones/M148.md) | Response parsing and Apply last response | ART | M | M36, M132, M141 | E |
| [M149](milestones/M149.md) | Prompt library and snippets | ART | S | M145, M96 | E |
| [M150](milestones/M150.md) | Agent hand-off and conversation export | ART | M | M145, M146, M72 | E |
| [M151](milestones/M151.md) | Fan-out prompting and comparison | ART | M | M146, M150, M116 | E |
| [M152](milestones/M152.md) | Session notes and bookmarks | UX | S | M95 | E |
| [M153](milestones/M153.md) | CLI-agent artifacts unification | ART | M | M131, M56, M140 | E |
| [M154](milestones/M154.md) | Disposable verification sandboxes | SEC | L | M140, M142 | E |
| [M155](milestones/M155.md) | Large artifact performance and streaming | PERF | M | M131, M133, M134 | E |
| [M156](milestones/M156.md) | Retention, cleanup and storage dashboard | UX | S | M131, M96 | E |
| [M157](milestones/M157.md) | Drop compatibility suite for real agent sandboxes | TEST | M | M137, M138 | E |
| [M158](milestones/M158.md) | Artifact pipeline security review | SEC | M | M140, M141, M142, M154, M136, M138 | E |
| [M159](milestones/M159.md) | Review queue | UX | M | M139, M142, M116 | E |
| [M160](milestones/M160.md) | Artifacts and Flow gate (v0.95) | REL | M | M131…M159 (29) | E |
| [M161](milestones/M161.md) | Threat model refresh and audit preparation | SEC | M | M160 | H |
| [M162](milestones/M162.md) | External security audit and remediation | SEC | L | M161 | H |
| [M163](milestones/M163.md) | Privacy audit and disclosures | SEC | M | M160 | H |
| [M164](milestones/M164.md) | Performance certification | PERF | M | M160, M128 | H |
| [M165](milestones/M165.md) | Reliability SLOs and self-healing | OBS | M | M160, M16, M28 | H |
| [M166](milestones/M166.md) | Compatibility certification matrix | TEST | M | M160, M47, M57, M63 | H |
| [M167](milestones/M167.md) | Distribution channels | REL | M | M21, M22, M106, M166 | H |
| [M168](milestones/M168.md) | Documentation site | DOCS | M | M160, M30 | H |
| [M169](milestones/M169.md) | Support and community infrastructure | DOCS | S | M168 | H |
| [M170](milestones/M170.md) | Website and marketing assets | DOCS | M | M168 | H |
| [M171](milestones/M171.md) | Sustainability and licensing decision | DOCS | S | M160 | H |
| [M172](milestones/M172.md) | Public beta program | REL | M | M160, M167 | H |
| [M173](milestones/M173.md) | Migration and upgrade testing | TEST | M | M160, M13, M14 | H |
| [M174](milestones/M174.md) | Release candidate hardening | TEST | M | M162, M163, M164, M165, M166, M172, M173 | H |
| [M175](milestones/M175.md) | v1.0 General Availability | REL | M | M167, M168, M169, M170, M171, M174 | H |
| [M176](milestones/M176.md) | Post-GA stabilization sprint | REL | M | M175 | H |
| [M177](milestones/M177.md) | Event bus and event catalogue | AUTO | M | M176, M72 | F |
| [M178](milestones/M178.md) | Rules engine core | AUTO | L | M177, M110 | F |
| [M179](milestones/M179.md) | Built-in action library | AUTO | M | M178 | F |
| [M180](milestones/M180.md) | Action sandboxing and permission prompts | SEC | M | M179, M154 | F |
| [M181](milestones/M181.md) | Rules UI and template gallery | UX | L | M178, M179, M96 | F |
| [M182](milestones/M182.md) | CI-failure to agent loop | AUTO | M | M81, M146, M179, M150 | F |
| [M183](milestones/M183.md) | Time, Focus and calendar-aware automation | AUTO | M | M178, M117 | F |
| [M184](milestones/M184.md) | Shell integration and command completion tracking | OS | M | M54, M179 | F |
| [M185](milestones/M185.md) | Session analytics store and privacy controls | INTEL | M | M177, M12 | F |
| [M186](milestones/M186.md) | Insights dashboard and weekly digest | INTEL | M | M185, M159 | F |
| [M187](milestones/M187.md) | Outcome-linked agent comparison | INTEL | M | M185, M142, M143 | F |
| [M188](milestones/M188.md) | On-device summarization | INTEL | L | M185, M150 | F |
| [M189](milestones/M189.md) | Semantic search over sessions and artifacts | INTEL | M | M188, M131 | F |
| [M190](milestones/M190.md) | Embedding signal for matching | SENSE | S | M189, M69 | F |
| [M191](milestones/M191.md) | Stuck-agent and anomaly detection | INTEL | M | M185, M38, M177 | F |
| [M192](milestones/M192.md) | Proactive suggestions with fatigue controls | INTEL | M | M191, M70, M176 | F |
| [M193](milestones/M193.md) | Usage-limit and rate-limit awareness | SENSE | S | M41, M191 | F |
| [M194](milestones/M194.md) | Standup and changelog generator | INTEL | S | M186, M84, M143 | F |
| [M195](milestones/M195.md) | Agent provenance ledger | ART | S | M144, M143 | F |
| [M196](milestones/M196.md) | MCP server | PLAT | L | M177, M131, M145 | F |
| [M197](milestones/M197.md) | MCP client bridge for rules | AUTO | M | M196, M178, M180 | F |
| [M198](milestones/M198.md) | Local API with OpenAPI and generated SDKs | PLAT | M | M177, M6, M9 | F |
| [M199](milestones/M199.md) | Event streaming interface | PLAT | S | M198 | F |
| [M200](milestones/M200.md) | Raycast AI and Apple Intelligence integrations | PLAT | M | M196, M99 | F |
| [M201](milestones/M201.md) | Automation and intelligence gate (v1.3) | REL | M | M178…M200 (23) | F |
| [M202](milestones/M202.md) | Plugin architecture | PLAT | XL | M198, M180 | G |
| [M203](milestones/M203.md) | Plugin SDK, templates and developer mode | PLAT | M | M202 | G |
| [M204](milestones/M204.md) | Signed adapter and plugin registry | PLAT | L | M202, M36, M180 | G |
| [M205](milestones/M205.md) | Community adapter program | PLAT | M | M204, M26, M37 | G |
| [M206](milestones/M206.md) | Themes, icon packs and glyph customization | UX | S | M123, M202 | G |
| [M207](milestones/M207.md) | Multi-Mac sync over the local network | PLAT | L | M198, M14 | G |
| [M208](milestones/M208.md) | Optional iCloud settings sync | PLAT | M | M207, M163 | G |
| [M209](milestones/M209.md) | Remote hosts and SSH-forwarded agents | OS | L | M54, M57, M72 | G |
| [M210](milestones/M210.md) | Dev containers, Codespaces and remote editor workspaces | OS | M | M209, M62 | G |
| [M211](milestones/M211.md) | iOS and iPadOS companion (read-only) | PLAT | XL | M208, M116 | G |
| [M212](milestones/M212.md) | Managed deployment and enterprise readiness | PLAT | L | M175, M163 | G |
| [M213](milestones/M213.md) | Localization wave 2 and community translations | I18N | M | M122, M168 | G |
| [M214](milestones/M214.md) | Platform feasibility: Linux and Windows spikes | PLAT | M | M2, M175 | G |
| [M215](milestones/M215.md) | Windows and Linux alpha (conditional) | PLAT | XL | M214 | G |
| [M216](milestones/M216.md) | Long-term maintenance and LTS | REL | S | M176, M205 | G |
| [M217](milestones/M217.md) | Architecture review and technical-debt reset | ARCH | M | M201, M202, M204 | G |
| [M218](milestones/M218.md) | Roadmap re-baseline and next horizon planning | DOCS | S | M217, M176 | G |

## 10. Track index

- **HARD** — Hardening: [M0](milestones/M0.md)
- **ARCH** — Architecture & Core (11): [M1](milestones/M1.md), [M2](milestones/M2.md), [M10](milestones/M10.md), [M12](milestones/M12.md), [M13](milestones/M13.md), [M14](milestones/M14.md), [M19](milestones/M19.md), [M35](milestones/M35.md), [M72](milestones/M72.md), [M108](milestones/M108.md), [M217](milestones/M217.md)
- **PROTO** — Protocol & IPC (7): [M5](milestones/M5.md), [M6](milestones/M6.md), [M7](milestones/M7.md), [M8](milestones/M8.md), [M23](milestones/M23.md), [M51](milestones/M51.md), [M54](milestones/M54.md)
- **SEC** — Security & Privacy (13): [M4](milestones/M4.md), [M9](milestones/M9.md), [M45](milestones/M45.md), [M74](milestones/M74.md), [M85](milestones/M85.md), [M134](milestones/M134.md), [M136](milestones/M136.md), [M154](milestones/M154.md), [M158](milestones/M158.md), [M161](milestones/M161.md), [M162](milestones/M162.md), [M163](milestones/M163.md), [M180](milestones/M180.md)
- **PERF** — Performance (5): [M11](milestones/M11.md), [M27](milestones/M27.md), [M128](milestones/M128.md), [M155](milestones/M155.md), [M164](milestones/M164.md)
- **OBS** — Observability & Diagnostics (5): [M15](milestones/M15.md), [M16](milestones/M16.md), [M17](milestones/M17.md), [M18](milestones/M18.md), [M165](milestones/M165.md)
- **TEST** — Quality & Testing (8): [M24](milestones/M24.md), [M25](milestones/M25.md), [M26](milestones/M26.md), [M28](milestones/M28.md), [M157](milestones/M157.md), [M166](milestones/M166.md), [M173](milestones/M173.md), [M174](milestones/M174.md)
- **REL** — Release & Distribution (16): [M3](milestones/M3.md), [M20](milestones/M20.md), [M21](milestones/M21.md), [M22](milestones/M22.md), [M31](milestones/M31.md), [M32](milestones/M32.md), [M91](milestones/M91.md), [M106](milestones/M106.md), [M130](milestones/M130.md), [M160](milestones/M160.md), [M167](milestones/M167.md), [M172](milestones/M172.md), [M175](milestones/M175.md), [M176](milestones/M176.md), [M201](milestones/M201.md), [M216](milestones/M216.md)
- **SENSE** — Agent & Browser Sensing (21): [M33](milestones/M33.md), [M34](milestones/M34.md), [M36](milestones/M36.md), [M37](milestones/M37.md), [M38](milestones/M38.md), [M39](milestones/M39.md), [M40](milestones/M40.md), [M41](milestones/M41.md), [M42](milestones/M42.md), [M43](milestones/M43.md), [M44](milestones/M44.md), [M46](milestones/M46.md), [M48](milestones/M48.md), [M49](milestones/M49.md), [M50](milestones/M50.md), [M52](milestones/M52.md), [M69](milestones/M69.md), [M70](milestones/M70.md), [M146](milestones/M146.md), [M190](milestones/M190.md), [M193](milestones/M193.md)
- **OS** — macOS, Editors & Terminals (16): [M47](milestones/M47.md), [M53](milestones/M53.md), [M55](milestones/M55.md), [M56](milestones/M56.md), [M57](milestones/M57.md), [M58](milestones/M58.md), [M59](milestones/M59.md), [M60](milestones/M60.md), [M61](milestones/M61.md), [M62](milestones/M62.md), [M63](milestones/M63.md), [M64](milestones/M64.md), [M65](milestones/M65.md), [M184](milestones/M184.md), [M209](milestones/M209.md), [M210](milestones/M210.md)
- **GIT** — Git & Forge (17): [M66](milestones/M66.md), [M67](milestones/M67.md), [M68](milestones/M68.md), [M71](milestones/M71.md), [M73](milestones/M73.md), [M75](milestones/M75.md), [M76](milestones/M76.md), [M77](milestones/M77.md), [M78](milestones/M78.md), [M79](milestones/M79.md), [M80](milestones/M80.md), [M81](milestones/M81.md), [M82](milestones/M82.md), [M83](milestones/M83.md), [M84](milestones/M84.md), [M86](milestones/M86.md), [M87](milestones/M87.md)
- **UX** — Experience & Accessibility (34): [M29](milestones/M29.md), [M88](milestones/M88.md), [M89](milestones/M89.md), [M90](milestones/M90.md), [M92](milestones/M92.md), [M93](milestones/M93.md), [M94](milestones/M94.md), [M95](milestones/M95.md), [M96](milestones/M96.md), [M97](milestones/M97.md), [M98](milestones/M98.md), [M100](milestones/M100.md), [M101](milestones/M101.md), [M102](milestones/M102.md), [M103](milestones/M103.md), [M104](milestones/M104.md), [M105](milestones/M105.md), [M107](milestones/M107.md), [M109](milestones/M109.md), [M117](milestones/M117.md), [M118](milestones/M118.md), [M119](milestones/M119.md), [M120](milestones/M120.md), [M123](milestones/M123.md), [M124](milestones/M124.md), [M125](milestones/M125.md), [M127](milestones/M127.md), [M129](milestones/M129.md), [M139](milestones/M139.md), [M152](milestones/M152.md), [M156](milestones/M156.md), [M159](milestones/M159.md), [M181](milestones/M181.md), [M206](milestones/M206.md)
- **NOTIF** — Notifications & Attention (7): [M110](milestones/M110.md), [M111](milestones/M111.md), [M112](milestones/M112.md), [M113](milestones/M113.md), [M114](milestones/M114.md), [M115](milestones/M115.md), [M116](milestones/M116.md)
- **ART** — Artifacts & Flow (19): [M131](milestones/M131.md), [M132](milestones/M132.md), [M133](milestones/M133.md), [M135](milestones/M135.md), [M137](milestones/M137.md), [M138](milestones/M138.md), [M140](milestones/M140.md), [M141](milestones/M141.md), [M142](milestones/M142.md), [M143](milestones/M143.md), [M144](milestones/M144.md), [M145](milestones/M145.md), [M147](milestones/M147.md), [M148](milestones/M148.md), [M149](milestones/M149.md), [M150](milestones/M150.md), [M151](milestones/M151.md), [M153](milestones/M153.md), [M195](milestones/M195.md)
- **AUTO** — Automation (6): [M177](milestones/M177.md), [M178](milestones/M178.md), [M179](milestones/M179.md), [M182](milestones/M182.md), [M183](milestones/M183.md), [M197](milestones/M197.md)
- **INTEL** — Local Intelligence & Insights (8): [M185](milestones/M185.md), [M186](milestones/M186.md), [M187](milestones/M187.md), [M188](milestones/M188.md), [M189](milestones/M189.md), [M191](milestones/M191.md), [M192](milestones/M192.md), [M194](milestones/M194.md)
- **PLAT** — Platform, Ecosystem & Sync (15): [M99](milestones/M99.md), [M196](milestones/M196.md), [M198](milestones/M198.md), [M199](milestones/M199.md), [M200](milestones/M200.md), [M202](milestones/M202.md), [M203](milestones/M203.md), [M204](milestones/M204.md), [M205](milestones/M205.md), [M207](milestones/M207.md), [M208](milestones/M208.md), [M211](milestones/M211.md), [M212](milestones/M212.md), [M214](milestones/M214.md), [M215](milestones/M215.md)
- **I18N** — Localization (3): [M121](milestones/M121.md), [M122](milestones/M122.md), [M213](milestones/M213.md)
- **DOCS** — Docs, Community & Business (7): [M30](milestones/M30.md), [M126](milestones/M126.md), [M168](milestones/M168.md), [M169](milestones/M169.md), [M170](milestones/M170.md), [M171](milestones/M171.md), [M218](milestones/M218.md)

## 11. Agent operating protocol

This section is normative for every AI agent working from this roadmap.

1. **Pick work:** choose the lowest-numbered milestone whose dependencies are all ✅ and which no one has claimed (status line in the milestone file + a branch named `m<N>/…`). Prefer critical-path items (§8). Never start a milestone after a gate until the gate is ✅.
2. **Understand:** read the milestone, its dependencies' *Completion notes*, linked ADRs, `AGENTS.md`, and §12 invariants. If anything is ambiguous, write the assumption in the PR description rather than guessing silently.
3. **Plan:** produce a short plan listing files and tests. If the estimate exceeds 1.5× the stated effort, stop and propose a split (`M<N>.1`, `M<N>.2`) as a PR to this repository's roadmap files before coding.
4. **Test first:** turn each acceptance criterion into a failing test or measurable check. Use fakes (M2, M24), not sleeps.
5. **Implement small, shippable steps:** feature-flag incomplete user-visible work; keep `main` releasable; no drive-by refactors outside scope.
6. **Verify:** run the verification block in the milestone file; include numbers (latency, memory, coverage) in the PR. Performance-affecting PRs must show bench results (M27).
7. **Security & privacy check:** answer in the PR: new permission? new network destination? new stored data? new parsing of untrusted input? If yes to any, update PRIVACY.md/store text/tests accordingly.
8. **Document:** user-visible strings localized; docs updated; ADR if a decision was made.
9. **Complete:** add *Completion notes* (what changed, deviations, measurements, follow-ups) to the milestone file; set `Status: ✅ Done (<merge sha>)`; update this file's status table if present.
10. **Escalate** (stop and ask a human) when: a change would weaken an invariant; a security finding is discovered; an upstream platform behavior contradicts the plan; two milestones need conflicting changes; budgets cannot be met without a design change.
11. **Never:** commit secrets/tokens or real user content in fixtures; add telemetry; disable lints without a reasoned `#[expect]`; auto-run code from artifacts; bypass CI.

**Review cadence:** every PR needs one human or independent-agent review; gates need a human sign-off recorded in the gate milestone's completion notes. Quarterly, a maintainer reviews estimates vs. actuals and re-baselines (M217–M218 formalize this at the end).

## 12. Invariants registry (do not regress)

Existing invariants from `AGENTS.md` are preserved (INV-01…07) and extended with new ones. Each must map to a named test/benchmark by M30.

| ID | Invariant | Source | Enforced by |
|---|---|---|---|
| INV-01 | Never block the Tokio runtime or hold a lock across blocking work: GUI launches use `spawn()`; all OS/Git/network work runs off the state lock. | AGENTS.md §4.1 (existing) | M0, M10, M11 |
| INV-02 | Sparkline/chart files are content-addressed; an existing non-empty file short-circuits rendering; cleanup never deletes another repo's files. | AGENTS.md §4.2 (existing, extended by H-032) | M0, M109 |
| INV-03 | Single-pass DOM extraction per evaluation; background tabs keep downloading ZIPs (probe path never skipped when hidden); baseline of pre-existing ZIPs is captured per conversation; diagnostic logs are batch-flushed (no per-event `storage.local.set`). | AGENTS.md §4.3 (existing, corrected: 6 s alarm assumption removed) | M0, M34, M39, M50 |
| INV-04 | Dashboard consumers receive reference-stable data: unchanged state produces no re-render (diff or subscription deltas). | AGENTS.md §4.4 (existing) | M0, M8, M102 |
| INV-05 | Menu bar titles are truncated (≤ 38 chars) with full text in tooltips; `Submenu` has no `subtitle` prop. | AGENTS.md §4.5 (existing) | M92, M104 |
| INV-06 | Drop Inbox downloads stream to `.part`, validate, atomically rename, delete the remote asset, and never re-download; prompts exclude `.git`. | AGENTS.md §4.6 (existing) | M133, M135, M137 |
| INV-07 | User-facing strings are localized in every supported locale; `i18n:check` reports 0 missing; no hard-coded language in UI or user-visible errors. | AGENTS.md §5 (existing) | M0, M121 |
| INV-08 | **Zero telemetry by default.** No network request leaves the machine except to user-configured forges/drop endpoints, adapter-registry file fetches (static, opt-out), and updater feeds. An egress test enforces this. | New — PRIVACY.md promise | M163 (test), all milestones |
| INV-09 | **Least privilege.** No new browser permission, macOS entitlement or TCC request without a just-in-time prompt, a documented reason, and a degraded mode when denied. | New | M45, M60, M97 |
| INV-10 | **Private IPC.** Sockets/locks/caches live in per-user 0700 directories; every connection is peer-authenticated; every method is scope-checked; every input is size-bounded. | New (H-003, H-007) | M0, M9 |
| INV-11 | **Untrusted content is data.** Page text, titles, archives, patches, filenames, MCP/tool outputs and plugin messages are never executed, interpolated into shells/scripts, or followed as instructions. | New | M134, M141, M158, M197 |
| INV-12 | **Reversible by default.** Any operation that changes a user's repository or settings is previewable, confirmable, and undoable (or clearly flagged as irreversible). | New | M82, M140, M144 |
| INV-13 | **Bounded resources.** Every cache, queue, map and log has a cap and an eviction policy; soak tests verify flat memory/fds/threads. | New (H-021, H-038) | M0, M13, M28 |
| INV-14 | **Idempotent, exactly-once user-visible effects.** A turn produces at most one notification; an artifact is captured/applied at most once; retries never duplicate side effects. | New | M0, M38, M72, M132 |
| INV-15 | **Honest state.** The UI distinguishes live / stale / unknown / blind (adapter cannot read the page); it never presents unknown as idle. | New | M37, M38, M88 |
| INV-16 | **Budgets are code.** Performance numbers live in `perf/budgets.toml` and CI fails on regression (daemon idle CPU, RSS, p99 latencies, content-script cost, UI latency). | New | M27, M128, M164 |

## 13. Risk register

| ID | Risk | Likelihood | Impact | Mitigation |
|---|---|---|---|---|
| R1 | Vendor UIs change constantly and break adapters | High | High | Declarative adapters + health canaries (M33–M37), community program (M205), nightly canaries (M216), fast data-only adapter updates (M204). |
| R2 | Browser platform changes (MV3 lifecycle, alarm limits, permissions, Safari gaps) | High | Med | Event-driven design, session-storage persistence, feature flags per capability (M50, M48, M49), compatibility matrix (M166). |
| R3 | macOS permission/API churn (Accessibility, Screen Recording, activation rules) | High | Med | Permission manager and graceful degradation (M60, M97), Developer ID signing for stable TCC identity (M21), yearly OS-beta checklist (M216). |
| R4 | Security incident (token leak, local privilege abuse, malicious artifact) | Med | Very high | M0 fixes, private IPC (M9), credential vault (M74), artifact safety + sandboxing (M134, M154, M158), external audit (M162). |
| R5 | Scope explosion — 218 milestones can sprawl | High | High | Phase gates (M32, M130, M160, M174, M201), strict effort estimates, split-don't-stretch rule, quarterly re-baseline (M217–M218). |
| R6 | AI-agent implementation drift (inconsistent style, hidden regressions) | Med | High | Invariants registry (§12), characterization tests first (M24), PR CI (M3), budgets in CI (M27), completion notes + human review at gates. |
| R7 | Raycast Store policy or API changes (binary download, menu bar refresh) | Med | Med | Native app and CLI as first-class (M89–M99), Store-compliance milestone (M106), Raycast treated as one client among several. |
| R8 | Apple notarization/signing or Sparkle key compromise | Low | Very high | Short-lived CI credentials, protected environment, key-rotation runbook and revocation path (M21, M22). |
| R9 | Performance regressions as features accumulate | Med | Med | Budgets enforced (M27, M128), snapshot architecture (M11), soak tests (M28), certification (M164). |
| R10 | Native/Swift expertise mismatch for agent contributors | Med | Med | Thin Swift client with generated bindings (M90), design tokens (M123), strong UI/snapshot tests, small view-models. |
| R11 | Privacy perception: Accessibility + browser access sounds invasive | Med | High | Radical transparency: data inventory UI, egress test, minimal snippets, open-source, audit summary (M13 fix, M163, M162). |
| R12 | Legal/ToS exposure from scraping private vendor APIs | Med | Med | Private-API probing opt-in, off by default and documented (M36); prefer official signals and user-visible UI; legal review before store submissions (M167). |
| R13 | Sustainability — maintainers burn out on adapter treadmill | Med | High | Community adapter program (M205), automation (M216), sustainability model (M171). |
| R14 | Optional/stretch items (iOS, Windows/Linux) distract from core | Med | Med | Explicitly conditional (M211, M214–M215); no dependencies from core milestones on them. |

## 14. Success metrics per phase

| Phase | Exit metrics |
|---|---|
| 0 Hardening | S1/S2 findings open = 0; PR CI required; v0.2.1 hotfix out within 1 week. |
| A Foundation | `dashboard.get` cost ≥ 3× lower than v0.2.0; zero polling; idle CPU < 0.3 %; fuzz/soak/chaos green; signed + notarized + auto-updating builds. |
| B Perception | ≥ 12 platforms with adapters and fixtures; matching precision ≥ 97 % at recall ≥ 85 %; CLI agents tracked for ≥ 4 tools; focus success ≥ 99 % on the matrix. |
| C Forge | CI/PR data fresh within 2 min; ≥ 3 forges; zero `gh` subprocesses; stale/offline states always visible. |
| D Native & UX | Time-to-first-notification < 5 min (new user); SUS ≥ 80; accessibility audit clean; 14 locales; popover open < 100 ms. |
| E Artifacts & Flow | ZIP/patch → reviewed branch in < 60 s hands-on; 0 writes outside repo in abuse tests; ≥ 90 % patch apply success on corpus. |
| H Launch to GA | External audit clean (no critical/high); egress test passes; certification matrix green; 1.0 live on all channels; no S1/S2 two weeks after GA. |
| F Automation & Intelligence | Rules used by ≥ 30 % of beta users (self-reported); ML features strictly opt-in and local; MCP clients interoperate. |
| G Ecosystem & Platform | ≥ 10 community adapters/plugins; plugin crash isolation proven; LTS branch maintained; platform decision recorded. |

## 15. Dependency overview

```mermaid
flowchart LR
  M0["M0 Hardening<br/>v0.3"] --> A["A Foundation<br/>M1–M32 · v0.5"]
  A --> B["B Perception<br/>M33–M72"]
  A --> C["C Forge & Git<br/>M73–M88"]
  B --> C
  B --> D["D Native & UX<br/>M89–M130 · v0.9"]
  C --> D
  D --> E["E Artifacts & Flow<br/>M131–M160 · v0.95"]
  E --> H["H Launch<br/>M161–M176 · v1.0 GA = M175"]
  H --> F["F Automation & Intelligence<br/>M177–M201 · v1.3"]
  F --> G["G Ecosystem & Platform<br/>M202–M218 · v2.0"]
```

Within phases, the main spines are: **protocol** M5→M6→M7→M8→M9→M23; **state** M10→M11→M12→M13→M72; **sensing** M33→M34→M36→M38→M39→M69; **native** M89→M90→M92→M93→M96; **artifacts** M131→M134→M140→M142→M143; **launch** M161…M175. The *Unblocks* line in every milestone file is generated from the real dependency graph.

## 16. Status tracking and change management

- Each milestone file has a status line: `⬜ Not started` → `🟨 In progress (branch, agent, date)` → `✅ Done (merge sha)` or `⛔ Dropped (reason)`.
- Changing scope, dependencies or numbering: open a PR that edits the affected milestone files and this roadmap; run `python tools/roadmap_lint.py` (included) which verifies numbering, dependency order, status vocabulary and links.
- New work discovered mid-flight: add a sub-milestone `M<N>.<k>` (never renumber existing milestones) and reference it from the parent.
- Findings found later than M0 are logged in `docs/findings.md` using the same `H-nnn` scheme and attached to an owning milestone.

## Appendix A — Glossary

| Term | Meaning |
|---|---|
| Adapter | Declarative description of how to read an agent product's state/artifacts from a web page |
| ASP | Agent Status Protocol — tiny open protocol for any tool to report agent state |
| Artifact | A captured deliverable (archive, patch, file, context pack) with provenance and safety report |
| CAS | Content-addressed store (blobs named by SHA-256) |
| Context pack | Budgeted, scrubbed bundle of repo context to hand to an agent |
| Session | Durable identity for an agent conversation/run, across tabs, restarts and kinds |
| Snapshot | Immutable, versioned view of daemon state served lock-free |
| Worktree | Additional git checkout used to isolate agent changes |
| TCC | macOS privacy permission database (Accessibility, Screen Recording, …) |
| Gate | Certification milestone ending a phase |

## Appendix B — Milestone file format

Every `milestones/M<N>.md` contains: header (phase, track, effort, target release, status, dependencies/unblocks) · **Goal** · **Why this matters** (grounded in the audited code) · **Scope — tasks** (checkboxes) · optional *Out of scope* / *Likely files* · **Acceptance criteria** (checkboxes) · **Verification plan** · **Risks & mitigations** · **Agent execution protocol** · **Definition of Done**. Agents append **Completion notes** when finished.
