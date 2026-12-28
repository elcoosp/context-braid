# AGENTS.md — ContextBraid Engineering & Workflow Guide

This file documents the architecture, build/deploy commands, performance invariants, and coding conventions of **ContextBraid** so any AI coding agent can work accurately without regressions.

---

## 1. Repository Architecture

ContextBraid is a local macOS workspace cockpit linking Git repositories, code editors, and browser AI agents inside Raycast:

- **`crates/braid-model/`** — Domain types (`ProjectWorkspace`, `TabContextPayload`, `MergedPr`), local configuration, repo discovery and the M69 multi-signal tab-to-repo matching engine (`match_v2.rs`: confidence, reasons and alternatives per binding; the legacy `match_tab_to_repo` is a wrapper over it).
- **`crates/braid-proto/`** — Line-delimited JSON IPC messages (`IpcMessage`, `BrowserCommand`).
- **`crates/braid-platform/`** — Capability traits (`WindowSystem`, `Notifier`, `Clock`, …) with a deterministic `FakePlatform`, plus the `cfg(target_os = "macos")` AppKit/CoreGraphics/AX/UNUserNotificationCenter implementation and localized notification copy.
- **`crates/braid-git/`** — Repository discovery (multi-root, M66), the watched git state engine (M67), worktrees as first-class workspaces (M68), git status, commit-velocity sparklines, the M109 graphics service (`graphics.rs`: tiny-skia chart rendering behind the `GraphicsService` trait — @1x/@2x and light/dark variants, SHA-256 content-addressed cache names embedding the exact repo id, 0700 per-user cache with an LRU byte cap, PNG served as bytes **and** file-URL path) and the async `Forge` abstraction with its reqwest/rustls GitHub provider (M73 — the `gh` subprocess is gone), the capability-reporting seam with the Bitbucket Cloud, Gitea/Forgejo and Azure DevOps providers (M79) and the safe git operations seam (`safe_ops.rs`) behind the `braid git` command with its store audit log (M82). the M66 T1 auto-detection sources (`auto_detect.rs`: editor workspaces + shell cwd history feed `gix`-validated candidates into the discovery engine's auto stage, honest `auto_detected` provenance, `[repos.auto_detect]` opt-out) and the cached diff service (`diff.rs`, M83) whose `diff.get` protocol method serves fast tree-pair diffs with rename/binary/LFS summarization, size caps and file-level pagination. and the repository-health seam (`health.rs`, M85) whose `repo.health` protocol method serves redacted secret findings (gitleaks-style rules + entropy over changed content, allow-list + baseline) and the working-tree health checks (untracked large files, missing ignores, stale branches, LFS misconfiguration, conflict markers), the nested-repository seam (`nested.rs`, M87) whose descent-aware discovery lists submodules and nested repos as independent child workspaces (`DiscoveredRepo.child_of`/`submodule`) and whose `child_repos` parent summary rides `ProjectWorkspace.child_repos`, and the forge freshness seam (`forge_freshness.rs`, M88) whose `Freshness{live, stale(since), unavailable(reason)}` states ride `ProjectWorkspace.forge_freshness` with per-field backoff (15 s base, 10 min cap) and the `[forge].offline` work-offline gate, and the commit/PR drafting seam (`draft.rs` + `draft_conventions.rs`/`draft_template.rs`/`draft_input.rs`, M84) whose conventions engine reads the commitlint config as data (never executed) and the bounded history, whose template engine renders `{{branch}}`/`{{issue}}`/`{{stats}}` (unknown placeholders stay verbatim) and whose heuristic summarizer groups the change set into scopes with a synchronous `SubjectRefiner` hook for on-device models (M188) — served by `braid commit-msg` (`cli_commit_msg.rs`) and always offline (A2), and the M142 review-and-test loop (`review.rs`, M142) whose `braid artifacts review` verb / `apply --review` on-apply trigger / opt-in daemon worker (`review_triggers.rs`) run the worktree's detected build→lint→test commands (`.braid-review.toml` argv config, Cargo, package.json scripts, Makefile, justfile) under the scrubbed-env tier (`env_clear` + the safe-ops allowlist, A2) with per-step deadlines and bounded ANSI-stripped logs (INV-13), recording the pass/fail status with the first failure excerpt as the artifact's review record (`artifact_reviews`, `artifact.reviewed`). and the M143 publish seam (`publish.rs`, M143) whose `braid artifacts publish` verb amends the tip (the M84 draft + the optional `Co-authored-by` trailer, off by default), pushes through the scrubbed-env tier, opens the PR through the `ForgePrCreate` write seam with the provenance footer and records `artifact.published` — protected branches demand the explicit `--confirm-protected` (INV-12). and the M144 undo/provenance seam (`undo.rs`, M144) whose `braid artifacts undo` verb runs the one-click revert (worktree + branch removal, the exact inverse of the apply) behind the safety checks (protected branches, uncommitted work needs `--confirm-dirty`, INV-12) and whose append-only ledger (`artifact_ledger`, `ArtifactService::ledger`/`mark_undone`/`prune_ledger`) records every operation with ids/shas/branches only — never file contents (A2) — served by `braid artifacts history` (T2) and `braid artifacts ledger` (T3 export/retention).
- **`crates/braid-daemon/`** — Daemon library: session state, dashboard, notification policy, Unix-socket server, Drop Inbox receiver; the M91 supervision seams (`docs/milestones/M91.md`): the `quit_daemon` v1 message (registry actor → `Effect::QuitDaemon` → the effects executor flips the shutdown watch → `server::graceful_shutdown_loop` drains persist → stop accepting → remove socket — the same loop SIGINT/SIGTERM drive) and the "Pause ContextBraid" gate (`NotificationsConfig.paused`, toggled over `update_config`, read back through `ConfigView`; while paused `effective_policies()` synthesizes no policies, so every delivery path stays quiet). The M107 `open -g raycast://…` menu-bar refresh hack is gone: clients subscribe to the M8 feed and refresh themselves. The M111 delivery tail is app-first (`app_notify.rs`): `Daemon::build` wraps the platform `Notifier` with the routing decision — while an `app`-role connection is subscribed (`notify.subscribe`, the M9 matrix's `Deliver` capability, REQ-036 lifecycle) the alert rides the §7 push pump as a `notify.deliver` event; only with no subscriber does the platform notifier fire, and the split is counted in the `notify.app_delivery`/`notify.helper_fallback` M17 counters. The v1 host subscription never sees `notify_deliver` payloads. M111 T2 removed the helper transport entirely: `braid notify-agent <json>` is a headless one-shot (`run_notification_agent_app` — AppKit setup, categories, auth round trip, one post, exit; the socket, flock and ~2 Hz poll loop are gone, A1) and the macOS `deliver_agent_alert` launches it through the plan-shaped `notify::agent_alert_plan` (`open -g -a <bundle> --args notify-agent <json>`, the app bundle carries the notification identity — bundle id, `AppIcon` asset catalog, T4); the osascript path is removed (a denied authorization skips the post honestly and the state is surfaced). M112 (`docs/milestones/M112.md`): notification content, grouping and imagery — the copy renders once daemon-side and rides `NotificationPayload.rendered` (`stamp_rendered_copy`; the app + one-shot share byte-identical copy), the vendor suffix cleanup is registry-driven (`registry/platforms.yaml` `titleSuffixes` → `clean_notification_body`; no vendor literal in code, A1), thread identity keys `cb-session-<id>` on the M72 session id (A2), `braid_model::relevance::relevance_score` rides `payload.relevance`, `InterruptionLevel` (time-sensitive by critical kind, passive for informational kinds, T3) maps onto `UNNotificationInterruptionLevel`, the digest copy is pluralized through `plural_key` (`_one/_few/_many/_other` in the 14 daemon locales), truncation is the per-locale `notif.body.max_chars` budget, and `[notifications.content] turn_summary` / `[notifications.attachments] enabled` gate the adapter-provided summary (off by default — PRIVACY.md) and the M109 sparkline attachment (resolved from the M11 snapshot, never rendered on the delivery path, INV-01). M111 T3: the notification-authorization state is a real `UNUserNotificationCenter.getNotificationSettings` round trip (`macos::notify::notification_authorization_state`, `notDetermined` → Unknown), a `notifications.authorization` doctor check with the `remedy.notifications.auth` grant guidance in all 14 locales, and the `notifications` row in the M97 permissions centre catalogue (`PermissionKind::Notifications`, wire + schema + TS validators + Swift projection regenerated).
- **`crates/braid-cli/`** — The shipped `braid` binary: subcommand dispatch (daemon/host/install/notify) and the installer; the M198 local API (`local_api.rs` route table → dispatcher/OpenAPI/SDKs) extended by the M199 event streaming seam (`cli_events.rs`: the `EventFeed` read seam over the M177 durable log, the NDJSON/SSE wire encoders and the shared `stream_events` follow core driving both `GET /v1/events` (own thread per stream, bounded stream cap, `cursor`/`follow`/`filter`/`format` negotiation, `events` scope) and `braid events --follow --filter --json`).
- **`crates/braid-host/`** — Native-messaging shim (length-prefixed stdio framing) run inside the `braid` binary via argv0 `braid-host`.
- **`safari-app/`** — The committed Safari Web Extension container (M48 T1): the converter-shaped Xcode project (`ContextBraid.app` + `ContextBraid Extension.appex`, bundle ids under `com.contextbraid.safari`), the Swift bridge (`SafariWebExtensionHandler` → `EnvelopeBridge` → `DaemonLink`) that rides the daemon-published App Group rendezvous (`crates/braid-daemon/src/app_group.rs`) to the daemon's UDS socket with the braid-host framing unchanged, the `ContextBraidExtensionTests` suite (envelope golden vectors + a real AF_UNIX round trip) CI runs on macOS (`safari-container` job), and the `www/` folder the `Scripts/sync-extension-resources.sh` syncs from the WXT `safari-mv2` output (`pnpm --filter @context-braid/extension build:safari`).
- **`crates/braid-core/`** — Deprecated shim re-exporting `braid-model`/`braid-proto` for one release.
- **`packages/raycast/`** — Raycast TypeScript/React extension (`@raycast/api`) with:
  - `src/index.tsx` — Main cockpit (`List` + `Detail` + Git/PR/Agent actions, including `⌘U` **Copy Agent ZIP Drop Prompt**).
  - `src/menu-bar.tsx` — macOS `MenuBarExtra` (grouped `Active` workspaces vs idle `Repositories`, semantic status icons, truncated tab titles).
  - `src/cycle-project.ts` & `src/jump-alert.ts` — Instant no-view commands.
  - `src/bootstrap.ts` — Downloads `braid-macos-universal` from GitHub Releases and installs `ContextBraid.app` + `com.contextbraid.daemon.plist`.
  - `src/locales/*/` — Lingui v5 message catalogs (one `.po` per supported locale) compiled via SWC (`@lingui/swc-plugin`).
- **`packages/swift-client/`** — The Swift twin of `packages/client` (M90 T1): the M91 `BraidLaunch` module (`LoginItemService`/`SMAppServiceRegistrar`: `SMAppService.agent(plistName:)` registration of the installer-embedded daemon agent plist with the approval-state mapping the menu bar/onboarding render, plus the fake `LoginItemRegistrar` the tests drive — the real path is compiled by the `swift-client` CI leg): `BraidClient` actor over the testable `BraidTransport` seam (`PosixSocketTransport` AF_UNIX, real framing) with the M23 handshake, REQ-002 correlation, `DashboardFeed` patch folding + seq-gap resync (M8), `ReconnectPolicy` backoff and `BraidClientFake`; the protocol types are generated (`schema/generated/ProtocolV2.swift` synced into `Sources/BraidClient/Generated/`, drift-pinned by `codegen --check`, M90 A2) and the domain payloads hand-mirrored in `BraidModels.swift`; the M95 session-detail verbs (`session.timeline`/`session.archive`/`worktree.create`/`artifact.apply`/`pack.build`) ride the generated twins.
- **`apps/ContextBraid/`** — The native app Xcode scaffold (M90 T1): SwiftUI lifecycle, `LSUIElement` agent app (`com.contextbraid.app`, macOS 14 floor per ADR 0020) rendering the M90 A1 debug dashboard through `BraidUI`'s `DashboardViewModel`/`DebugDashboardView`; the M93 cockpit window, the M94 command palette and the M95 session detail window (`SessionDetailView.swift` over `SessionDetailState`/`SessionDetailViewModel`, opened by the T3 deep link `braid://session/<id>` — the scheme rides `Info.plist`'s `CFBundleURLTypes`, M99 owns the full surface); CI's `swift-client` job builds it unsigned and runs the package's `swift test` (M90 T3). The M111 app channel lives here: `NotificationDeliveryService.swift` registers the `cb-agent-alert` categories, subscribes its own session through `BraidClient.subscribeNotifications()` (the generated `NotifySubscribeResult` + hand-mirrored `NotificationDelivery`) and posts via `UNUserNotificationCenter`; the `notify-agent <json>` argv route in `ContextBraidApp.init` posts one alert and exits (the T2 one-shot fallback), and clicks route through the daemon's `tab.focus`/`repo.mute` (`NotificationActionRouter`). The `Assets.xcassets/AppIcon.appiconset` carries the T4 notification identity (`ASSETCATALOG_COMPILER_APPICON_NAME = AppIcon`). M120 (`docs/milestones/M120.md`) added the accessibility layer: the sans-UI decision cores `BraidDesign/ContrastTokens.swift` (WCAG 2.x ratio math over the token RGB twins, the Increase Contrast palette variants, `alertColor`/`accentColor(increasedContrast:)` every alert/accent tint resolves through) and `BraidUI/AccessibilityPresentation.swift` (the distinct shape+word status vocabulary `statusIndicator(status:)` — cockpit rows carry the visible `statusWord`; widget rows read the `widget.a11y.state.*` catalog keys), with the per-surface audit protocol in `docs/accessibility-audit.md` and the scripted checks in `Tests/BraidUITests/AccessibilityPresentationTests.swift`. M126 (`docs/milestones/M126.md`) added the feedback pane: the daemon-independent settings pane (`FeedbackView.swift` over `BraidUI`'s `FeedbackState.swift`/`FeedbackViewModel.swift`/`FeedbackDoctorRunner.swift`) composes an explicit report locally — environment lines only (no content fields exist), the M16 doctor summary spawned through `braid doctor --json` only on opt-in (the doctor stays CLI-side per the M103 precedent, never a wire method) and the redacted support bundle through `braid doctor --bundle --out` only after the manifest preview and the explicit save-panel consent — and opens the prefilled issue in the user's browser through the local rate limiter (T3, `.github/ISSUE_TEMPLATE/adapter_request.yml`/`platform_request.yml`); drafts persist atomically to the private (0700) Application Support store on every edit (A2), and ContextBraid itself never sends anything anywhere (INV-08). M127 (`docs/milestones/M127.md`) added the keyboard model: the single map `design/shortcuts.json` generates the Swift catalogue (`BraidUI/ShortcutMapData.gen.swift`), the Raycast constants (`packages/raycast/src/shortcutMap.gen.ts`) and the docs table (`docs/keyboard.md`) through `scripts/shortcuts/sync.mjs` (drift-gated as `pnpm run shortcuts:check`, the design-token pipeline's twin); the app-wide ⌘/ cheat-sheet overlay (`ShortcutCheatSheetView.swift` over `BraidUI`'s `ShortcutMap`/`ShortcutContext`) renders the presenting window's rows from the map in the cockpit, palette, session-detail and settings windows; the Raycast action shortcuts render from the map too (the T1 `aligns` pins: the editor action moved from Raycast's `Common.Edit` ⌘E to the cockpit's ⌘O, the agent-inbox jump from ⌘J to the ⌥A both Raycast contexts share), and the M98 recorder's conflict gate extends to the map (`HotKeyConflict.inApp` — a global candidate shadowing an in-app binding is refused before saving, and the Shortcuts pane lists the per-context in-app bindings read-only).
- **`packages/extension/`** — WXT WebExtension (`chrome-mv3` and `firefox-mv2`) detecting AI agent tabs (registry-driven since M35: the chat agents Z.ai, Qwen, Gemini,
  Google AI, DeepSeek, Claude, ChatGPT, Perplexity, Mistral, Grok, Microsoft Copilot and,
  since M43, the coding agents Codex, Jules, Devin and GitHub Copilot), auto-downloading newly generated `.zip` artifacts in background/minimized windows, and relaying tab context via Native Messaging., the issue and ticket linking seam (`crates/braid-model/src/issues.rs` key parser, `issue_connectors.rs` optional Linear/Jira connectors, `forge_worker/issues.rs` cache behind the off-by-default `[issue_links]` gate — M80, whose branch-issue payloads ride `ProjectWorkspace.issue_links`), and the monorepo awareness seam (`monorepo.rs`, M86) whose workspace detection feeds the matcher's package intel and `ProjectWorkspace.sub_projects`, and the artifact store (M131: `crates/braid-model/src/artifact.rs` schema + `crates/braid-store/src/cas.rs` content-addressed blobs at `<run dir>/artifacts/cas/<sha256>` + `crates/braid-store/src/artifacts.rs` service — hash-deduped atomic ingest, integrity-verified reads, quota/retention hooks, `artifact.*` events, served by `braid artifacts` (`cli_artifacts.rs`) with schema v6 replacing the `artifacts_stub`), and the M134 archive-inspection seam (`crates/braid-store/src/inspection.rs`: bounded central-directory parse behind the `ArchiveInspector` trait — zip-slip/absolute/symlink-escape/device/case-duplicate/zip-bomb-ratio+total/executable/hidden-path/embedded-archive/encrypted detection, `ok|warn|block` reports with a file tree, `EntrySecretScanner` hook the daemon wires to the M85 scanner; the Drop Inbox gate fails closed before the rename and artifact ingest fills `SafetyReport` + advances `received → inspected`)

---

## 2. Build, Lint & Test Commands (Always Run Before Committing)

### Rust Daemon & Native Host
```bash
just check                # fmt + clippy (pedantic, denied) + tests + benches + the xtask gate set
cargo test --workspace
cargo build --release --package braid-cli
cargo run -p xtask -- budgets --check       # daemon budgets (M27) vs perf/last-loadtest.json
cargo run -p xtask -- budgets --check-app   # app budgets (M128) vs perf/last-appmetrics.json —
                                            # the report the ContextBraidPerfTests XCTest bundle
                                            # writes from inside the app; CI runs it on the
                                            # pinned macOS leg (`app-budgets` job)
cargo run -p xtask -- perf-certify --check   # M164 reference-machine certification ledger
                                            # (perf/certification.toml) + the docs/performance.md
                                            # drift pin; `--write-page` regenerates the page
```

### Raycast Extension (`packages/raycast`)
> **Important:** `npx ray lint` automatically runs **ESLint**, **Prettier 3.10.1**, TypeScript checks, and Raycast Store metadata validation. Always run it before committing UI/i18n changes.
```bash
cd packages/raycast
pnpm run i18n:extract
pnpm run i18n:check       # Must pass with 0 missing translations across all 14 locales
pnpm run i18n:compile
npx ray lint              # Must pass with 0 errors and 0 warnings
pnpm build
```

### Browser Extension (`packages/extension`)
```bash
pnpm --filter @context-braid/extension test:unit
pnpm --filter @context-braid/extension build
pnpm --filter @context-braid/extension build:firefox
```

---

## 3. Local macOS Binary Deployment (Critical!)

The active daemon binary is **NOT** run from `target/release/braid` or `packages/raycast/assets/`. On macOS, `launchd` (`~/Library/LaunchAgents/com.contextbraid.daemon.plist`) executes:
- `~/Library/Application Support/ContextBraid/ContextBraid.app/Contents/MacOS/braid`
- `~/Library/Application Support/ContextBraid/bin/braid`

Whenever Rust code in `crates/` changes, redeploy locally with `./scripts/deploy-local.sh` (M30 T2 — the snippet was externalized out of this file because the markdown escaping corrupted `\$HOME` into a literal, so copy-paste set `PLIST` to the string `$HOME/…` instead of the home dir):
```bash
./scripts/deploy-local.sh
```
> Always `codesign --force --sign -` after replacing the binary on Apple Silicon, otherwise macOS Gatekeeper/AMFI will `SIGKILL` the process on launch. The script does this for you; only skip it if you sign with a Developer ID beforehand.

---

## 4. Performance & Architecture Invariants (Do Not Regress)

1. **Non-blocking Tokio runtime (`crates/braid-platform/src/macos_impl.rs`):**
   - Never call `.output()` on fire-and-forget UI commands (`open -a Terminal`, `afplay`, `osascript`). Always use `.spawn()` so Tokio worker threads never block on GUI launches.
2. **Deterministic PNG Sparkline Cache (`crates/braid-git/src/chart_png.rs`):**
   - Chart filenames are content-addressed. Keep the early `out_path.metadata().map(|m| m.len() > 0)` check before allocating the RGBA buffer to avoid redundant disk writes.
3. **Single-Pass DOM Extraction & Background Auto-Download (`packages/extension/`):**
   - Keep `findZipDownloadTargets` as a single combined `querySelectorAll` sweep in `src/core/extractor.ts`.
   - `content/index.ts` captures a baseline of pre-existing `.zip` links on mount (`2.6s` after boot) so historical conversation artifacts are never re-downloaded.
   - `FORCE_CONTEXT_PROBE` (triggered every 6s via `browser.alarms` and on `webRequest.onCompleted`) must always invoke `safeEvaluate(true)` so new ZIPs auto-download even when browser tabs are hidden or windows are minimized.
   - Background telemetry (`cb_autodownload_logs` in `browser.storage.local`) is flushed in batches every `1500ms` in `entrypoints/background/index.ts` — never revert to synchronous per-event `storage.local.set`.
4. **Reference-Stable Raycast Dashboard (`packages/raycast/src/lib/live.ts`):**
   - Since M102 the cockpit consumes `dashboard.subscribe` through the shared client (`LiveDashboard`) instead of polling every 1500 ms. Keep the composite snapshot reference-stable (INV-04): unchanged feed state keeps the previous array reference so idle React trees never re-render.
5. **Menu Bar Submenu Width (`packages/raycast/src/menu-bar.tsx`):**
   - Always truncate tab titles (`<= 38 chars`) with full text in `tooltip` so long Google AI / search queries never stretch the macOS menu bar popover across the screen.
   - Note that `@raycast/api`'s `MenuBarExtra.Submenu` does **not** accept a `subtitle` prop; encode compact status badges (`●`, `⚡`, `✓`, `~dirty`) into `title`.

6. **Agent ZIP Drop Inbox (`crates/braid-daemon/src/drop_inbox.rs` + `drop_transport.rs` + `drop_scheduler.rs`, M135):**
   - `spawn_sync_drop_inbox()` runs whenever a tracked AI session transitions out of `Working` (`confirmed_working`, `sync.rs`), executing at most three polls per completed turn on the `PollWindows` schedule (`0s`, `12s`, `48s` — exponential, capped) with conditional requests; an unconfigured drop makes zero API calls (M135 A2). The transport (GitHub release / GitHub repo branch / local or iCloud Drive folder / S3-compatible bucket) is selected by the `transport` key in `~/Library/Application Support/ContextBraid/drop.json`; a legacy file without the key keeps working as the GitHub release transport (A3).
   - Every transport lands archives through the same download manager pipeline (`DownloadManager` over the routing source): stream to a `.part` file, the M134 inspection gate, atomic rename into `~/Downloads`, then delete the remote artifact (INV-06: never re-download; a failed delete marks the entry consumed for the session). The archive also ingests into the M131 artifact store (origin `drop_inbox`, best-effort).
   - Keep `-x "*.git*"` in the `⌘U` prompt template so downstream ship tools accept the archive cleanly.

### Invariants registry (INV-01…INV-16)

`ROADMAP.md` §12 is the authoritative registry; this table is the doc side of
the same mapping — every invariant cites the named test or benchmark that
enforces it (M30 A2). `cargo run -p xtask -- docs-lint` fails CI when a cited
test disappears or the citation drifts, so neither side can rot silently.

| ID | Invariant (short) | Enforcing test / bench |
|---|---|---|
| INV-01 | Tokio runtime never blocks; OS/Git/network work runs off the state lock | `crates/braid-platform/tests/fake_platform_scriptable.rs` |
| INV-02 | Chart files are content-addressed; an existing non-empty file short-circuits rendering | `crates/braid-git/tests/graphics.rs` |
| INV-03 | Single-pass DOM extraction; hidden tabs keep downloading; logs batch-flushed | `crates/braid-daemon/tests/download_manager.rs` |
| INV-04 | Dashboard data is reference-stable; unchanged state never re-renders | `crates/braid-daemon/tests/dashboard_subscription.rs` |
| INV-05 | Menu-bar titles truncated (≤ 38 chars), full text in tooltips; no `subtitle` prop | `crates/braid-platform/tests/golden_notifications.rs` |
| INV-06 | Drop Inbox streams → validates → renames → deletes; never re-downloads | `crates/braid-daemon/tests/drop_inbox_properties.rs` |
| INV-07 | User-facing strings localized in every supported locale; 0 missing | `crates/braid-platform/tests/golden_notifications.rs` |
| INV-08 | Zero telemetry by default; the egress test enforces it | `crates/braid-daemon/tests/logging_redaction.rs` |
| INV-09 | Least privilege for permissions/entitlements/TCC; degraded mode when denied | `crates/braid-platform/tests/permission_discovery.rs` |
| INV-10 | Private IPC: 0700 dirs, peer auth, scope checks, size-bounded inputs | `crates/braid-daemon/tests/transport_security.rs` |
| INV-11 | Untrusted content is data, never instructions | `crates/braid-store/tests/inspection.rs` |
| INV-12 | Reversible by default; preview/confirm/undo for state changes | `crates/braid-git/tests/safe_ops.rs` |
| INV-13 | Bounded resources: every cache/queue/log has a cap and eviction | `crates/braid-store/tests/store_behavior.rs` |
| INV-14 | Idempotent, exactly-once user-visible effects | `crates/braid-daemon/tests/pr_notification.rs` |
| INV-15 | Honest state: live / stale / unknown / blind are distinct | `crates/braid-model/tests/adapter_health.rs` |
| INV-16 | Budgets are code (`perf/budgets.toml`); CI fails on regression | `crates/braid-daemon/benches/state_churn_bench.rs` |

---

## 5. Localization Rules (14 Locales)

- Supported locales (M122 wave 1): `en`, `fr`, `zh-CN`, `zh-TW`, `pt-BR`, `ja`, `de`, `es`, `it`, `nl`, `pl`, `ru`, `tr`, `ko`.
- Wrap all user-facing strings in Raycast with Lingui macros (`t` or `plural` from `@lingui/core/macro`).
- Browser extension store metadata lives in `packages/extension/public/_locales/{en,fr,zh_CN,ja,de,es,ko}/messages.json` (note `zh_CN` with underscore for WebExtensions vs `zh-CN` with hyphen for Lingui).
- After adding or modifying any `t` string, run `pnpm run i18n:extract --clean`, translate all 14 `.po` files, and verify `pnpm run i18n:check` outputs `0 missing`.

---

## 6. Debugging & Telemetry

- **Daemon logs:** `~/Library/Logs/ContextBraid/braidd.log` and `braidd.err.log` (private, 0700 dir; M0 H-005 — no longer in `/tmp`; or `./scripts/live-logs.sh`).
- **Extension auto-download logs:** Open the ContextBraid Service Worker DevTools console in `brave://extensions` / `chrome://extensions` and run:
  ```js
  chrome.storage.local.get('cb_autodownload_logs', (d) => console.table(d.cb_autodownload_logs));
  ```
- **Reloading after extension build:** Reloading the extension (`↻`) on `brave://extensions` automatically re-injects the updated content script into all open AI tabs via `probeAllOpenAiTabs()` — no need to refresh open browser tabs.

## 7. Icon Asset Single Source of Truth
- `docs/logo.png` (1024x1024 transparent PNG) is the raw logo mark used in README/docs.
- `docs/icons/{main,cockpit,cycle,alert}.png` (1024x1024 master artworks on `#0D1628`) are the single sources of truth for all macOS squircle icons (Raycast commands, Menu Bar, browser extension, Store listings, and `docs/icon-squircle.png` embedded in `crates/braid-cli/src/installer.rs` for `AppIcon.icns`).
- Run `pnpm icons:sync` (or `just icons`) after any change to `docs/icons/*.png`.

---

## 8. Release & Custom Banner Workflow

The release train is **generated, not hand-written** — the canonical policy
(versioning, compatibility promises, deprecation windows) lives in
[`docs/releasing.md`](docs/releasing.md) (M31):

1. **Bump the version:** `node scripts/sync-version.mjs --set vX.Y.Z` writes
   every manifest (`Cargo.toml`, all `package.json`s, `wxt.config.ts`,
   `store-listing.yml`); `cargo run -p xtask -- version-check` fails the PR
   when any component manifest diverges from the workspace version (M31 A2).
2. **Dry-run the notes on a fork:** `git-cliff --unreleased` prints the
   release body that the next tag would produce to stdout, without writing
   anything (M31 A1; git-cliff 2.x has no `--dry-run` flag).
3. **Tag:** `git tag vX.Y.Z && git push origin vX.Y.Z` triggers
   `.github/workflows/release.yml` — CI gates, universal macOS binary,
   extension ZIPs, SBOMs, sign/notarize (M21) — and publishes the GitHub
   Release **with release notes generated by git-cliff from Conventional
   Commits** (`cliff.toml`, M31 A1: tagging produces complete notes without
   manual editing; no `gh release edit` ritual).
4. **Banner (optional, scripted, never blocking):** `just banner vX.Y.Z`
   imports the Google Stitch banner from `~/Downloads` via Apple Vision OCR
   (`./scripts/import-release-banner.sh`) and renames it to
   `docs/releases/banner-vX.Y.Z.png` — commit it and attach it to the
   published release if wanted. Visual language: deep obsidian-navy
   `#0D1628`, the braided-knot mark with coral-to-cyan highlights, a
   `RELEASE vX.Y.Z` badge (see `docs/releases/`).

---

## 9. Milestone workflow

Work is planned in [`ROADMAP.md`](ROADMAP.md) and executed one milestone at a
time; every milestone is a self-contained work order in
[`docs/milestones/`](docs/milestones/):

1. **Pick the earliest row whose deliverables are not done** — verify with
   evidence: a status line is a claim, not a fact, so grep for the real seam
   before believing it. `CONTRIBUTING.md` §4 has the picker details; a
   milestone's scope may never silently stretch past 1.5× its estimate (file
   a split proposal `M<NN>.<k>` instead).
2. **Read first:** the milestone file, every milestone it depends on,
   `ROADMAP.md` §11 (agent protocol) and §12 (invariants registry), the ADRs
   it references (§10 below), and this file.
3. **Branch:** `m<NN>/<short-slug>` — one milestone per PR train; split PRs
   only along the task list, never across milestones.
4. **Plan, then tests:** write the plan into the PR body; pin each acceptance
   criterion with a failing test that quotes the plan line and exercises the
   real seam, then implement to green.
5. **Gates before hand-off:** `just check` (fmt, clippy pedantic with
   warnings denied, tests, benches, the xtask gate set) plus `pnpm -r
   typecheck` and `pnpm run check:sync` when TypeScript or locales move.
6. **Hand-off:** append `## Completion notes` to the milestone file, flip the
   status line (`⬜ Not started` → `✅ Done (…)` with evidence), and fill in
   `.github/pull_request_template.md` for the reviewer.

---

## 10. ADR process

Architecture decisions live in [`docs/adr/`](docs/adr/) as numbered
`NNNN-kebab-title.md` files, indexed from
[`docs/README.md`](docs/README.md). The key decisions D-01…D-14 of
`ROADMAP.md` §5 are the source ADRs — each records the decision, its
rationale and the milestone that decided it.

- **When to write one:** any decision that is expensive to reverse or that
  later milestones must build on (new protocol semantics, a new store, a new
  distribution surface, a new class of external dependency). Feature work
  inside an existing decision does not need an ADR.
- **How:** follow the structure of the existing ADRs (context → decision →
  consequences), take the next free number (`ls docs/adr`), link it from the
  docs index, and reference it from the milestone that lands it.
- **Superseding:** the new ADR names the old one and the old file gets a
  superseded-by note — ADRs are immutable after merge, never deleted.

---

## 11. Glossary

Source of truth: `ROADMAP.md` Appendix A. The terms every contributor needs:

| Term | Meaning |
|---|---|
| Adapter | Declarative description of how to read an agent product's state/artifacts from a web page |
| ASP | Agent Status Protocol — tiny open protocol for any tool to report agent state |
| Artifact | A captured deliverable (archive, patch, file, context pack) with provenance and safety report |
| CAS | Content-addressed store (blobs named by SHA-256) |
| Context pack | Budgeted, scrubbed bundle of repo context to hand to an agent |
| Daemon (`braidd`) | The local Rust source of truth; every front-end is a client of its protocol |
| Drop Inbox | The pipeline that receives agent-produced archives, inspects and lands them |
| Session | Durable identity for an agent conversation/run, across tabs, restarts and kinds |
| Snapshot | Immutable, versioned view of daemon state served lock-free |
| Worktree | Additional git checkout used to isolate agent changes |
| TCC | macOS privacy permission database (Accessibility, Screen Recording, …) |
| Gate | Certification milestone ending a phase (M32, M130, M160, M174, M201) |
