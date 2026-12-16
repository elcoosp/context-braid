# AGENTS.md — ContextBraid Engineering & Workflow Guide

This file documents the architecture, build/deploy commands, performance invariants, and coding conventions of **ContextBraid** so any AI coding agent can work accurately without regressions.

---

## 1. Repository Architecture

ContextBraid is a local macOS workspace cockpit linking Git repositories, code editors, and browser AI agents inside Raycast:

- **`crates/braid-model/`** — Domain types (`ProjectWorkspace`, `TabContextPayload`, `MergedPr`), local configuration, repo discovery and the M69 multi-signal tab-to-repo matching engine (`match_v2.rs`: confidence, reasons and alternatives per binding; the legacy `match_tab_to_repo` is a wrapper over it).
- **`crates/braid-proto/`** — Line-delimited JSON IPC messages (`IpcMessage`, `BrowserCommand`).
- **`crates/braid-platform/`** — Capability traits (`WindowSystem`, `Notifier`, `Clock`, …) with a deterministic `FakePlatform`, plus the `cfg(target_os = "macos")` AppKit/CoreGraphics/AX/UNUserNotificationCenter implementation and localized notification copy.
- **`crates/braid-git/`** — Repository discovery (multi-root, M66), the watched git state engine (M67), worktrees as first-class workspaces (M68), git status, commit-velocity sparklines, the M109 graphics service (`graphics.rs`: tiny-skia chart rendering behind the `GraphicsService` trait — @1x/@2x and light/dark variants, SHA-256 content-addressed cache names embedding the exact repo id, 0700 per-user cache with an LRU byte cap, PNG served as bytes **and** file-URL path) and the async `Forge` abstraction with its reqwest/rustls GitHub provider (M73 — the `gh` subprocess is gone), the capability-reporting seam with the Bitbucket Cloud, Gitea/Forgejo and Azure DevOps providers (M79) and the safe git operations seam (`safe_ops.rs`) behind the `braid git` command with its store audit log (M82). and the cached diff service (`diff.rs`, M83) whose `diff.get` protocol method serves fast tree-pair diffs with rename/binary/LFS summarization, size caps and file-level pagination. and the repository-health seam (`health.rs`, M85) whose `repo.health` protocol method serves redacted secret findings (gitleaks-style rules + entropy over changed content, allow-list + baseline) and the working-tree health checks (untracked large files, missing ignores, stale branches, LFS misconfiguration, conflict markers), the nested-repository seam (`nested.rs`, M87) whose descent-aware discovery lists submodules and nested repos as independent child workspaces (`DiscoveredRepo.child_of`/`submodule`) and whose `child_repos` parent summary rides `ProjectWorkspace.child_repos`, and the forge freshness seam (`forge_freshness.rs`, M88) whose `Freshness{live, stale(since), unavailable(reason)}` states ride `ProjectWorkspace.forge_freshness` with per-field backoff (15 s base, 10 min cap) and the `[forge].offline` work-offline gate, and the commit/PR drafting seam (`draft.rs` + `draft_conventions.rs`/`draft_template.rs`/`draft_input.rs`, M84) whose conventions engine reads the commitlint config as data (never executed) and the bounded history, whose template engine renders `{{branch}}`/`{{issue}}`/`{{stats}}` (unknown placeholders stay verbatim) and whose heuristic summarizer groups the change set into scopes with a synchronous `SubjectRefiner` hook for on-device models (M188) — served by `braid commit-msg` (`cli_commit_msg.rs`) and always offline (A2), and the M142 review-and-test loop (`review.rs`, M142) whose `braid artifacts review` verb / `apply --review` on-apply trigger / opt-in daemon worker (`review_triggers.rs`) run the worktree's detected build→lint→test commands (`.braid-review.toml` argv config, Cargo, package.json scripts, Makefile, justfile) under the scrubbed-env tier (`env_clear` + the safe-ops allowlist, A2) with per-step deadlines and bounded ANSI-stripped logs (INV-13), recording the pass/fail status with the first failure excerpt as the artifact's review record (`artifact_reviews`, `artifact.reviewed`). and the M143 publish seam (`publish.rs`, M143) whose `braid artifacts publish` verb amends the tip (the M84 draft + the optional `Co-authored-by` trailer, off by default), pushes through the scrubbed-env tier, opens the PR through the `ForgePrCreate` write seam with the provenance footer and records `artifact.published` — protected branches demand the explicit `--confirm-protected` (INV-12). and the M144 undo/provenance seam (`undo.rs`, M144) whose `braid artifacts undo` verb runs the one-click revert (worktree + branch removal, the exact inverse of the apply) behind the safety checks (protected branches, uncommitted work needs `--confirm-dirty`, INV-12) and whose append-only ledger (`artifact_ledger`, `ArtifactService::ledger`/`mark_undone`/`prune_ledger`) records every operation with ids/shas/branches only — never file contents (A2) — served by `braid artifacts history` (T2) and `braid artifacts ledger` (T3 export/retention).
- **`crates/braid-daemon/`** — Daemon library: session state, dashboard, notification policy, Raycast menu-bar refresh, Unix-socket server, Drop Inbox receiver.
- **`crates/braid-cli/`** — The shipped `braid` binary: subcommand dispatch (daemon/host/install/notify) and the installer; the M198 local API (`local_api.rs` route table → dispatcher/OpenAPI/SDKs) extended by the M199 event streaming seam (`cli_events.rs`: the `EventFeed` read seam over the M177 durable log, the NDJSON/SSE wire encoders and the shared `stream_events` follow core driving both `GET /v1/events` (own thread per stream, bounded stream cap, `cursor`/`follow`/`filter`/`format` negotiation, `events` scope) and `braid events --follow --filter --json`).
- **`crates/braid-host/`** — Native-messaging shim (length-prefixed stdio framing) run inside the `braid` binary via argv0 `braid-host`.
- **`crates/braid-core/`** — Deprecated shim re-exporting `braid-model`/`braid-proto` for one release.
- **`packages/raycast/`** — Raycast TypeScript/React extension (`@raycast/api`) with:
  - `src/index.tsx` — Main cockpit (`List` + `Detail` + Git/PR/Agent actions, including `⌘U` **Copy Agent ZIP Drop Prompt**).
  - `src/menu-bar.tsx` — macOS `MenuBarExtra` (grouped `Active` workspaces vs idle `Repositories`, semantic status icons, truncated tab titles).
  - `src/cycle-project.ts` & `src/jump-alert.ts` — Instant no-view commands.
  - `src/bootstrap.ts` — Downloads `braid-macos-universal` from GitHub Releases and installs `ContextBraid.app` + `com.contextbraid.daemon.plist`.
  - `src/locales/*/` — Lingui v5 message catalogs (one `.po` per supported locale) compiled via SWC (`@lingui/swc-plugin`).
- **`packages/extension/`** — WXT WebExtension (`chrome-mv3` and `firefox-mv2`) detecting AI agent tabs (registry-driven since M35: the chat agents Z.ai, Qwen, Gemini,
  Google AI, DeepSeek, Claude, ChatGPT, Perplexity, Mistral, Grok, Microsoft Copilot and,
  since M43, the coding agents Codex, Jules, Devin and GitHub Copilot), auto-downloading newly generated `.zip` artifacts in background/minimized windows, and relaying tab context via Native Messaging., the issue and ticket linking seam (`crates/braid-model/src/issues.rs` key parser, `issue_connectors.rs` optional Linear/Jira connectors, `forge_worker/issues.rs` cache behind the off-by-default `[issue_links]` gate — M80, whose branch-issue payloads ride `ProjectWorkspace.issue_links`), and the monorepo awareness seam (`monorepo.rs`, M86) whose workspace detection feeds the matcher's package intel and `ProjectWorkspace.sub_projects`, and the artifact store (M131: `crates/braid-model/src/artifact.rs` schema + `crates/braid-store/src/cas.rs` content-addressed blobs at `<run dir>/artifacts/cas/<sha256>` + `crates/braid-store/src/artifacts.rs` service — hash-deduped atomic ingest, integrity-verified reads, quota/retention hooks, `artifact.*` events, served by `braid artifacts` (`cli_artifacts.rs`) with schema v6 replacing the `artifacts_stub`), and the M134 archive-inspection seam (`crates/braid-store/src/inspection.rs`: bounded central-directory parse behind the `ArchiveInspector` trait — zip-slip/absolute/symlink-escape/device/case-duplicate/zip-bomb-ratio+total/executable/hidden-path/embedded-archive/encrypted detection, `ok|warn|block` reports with a file tree, `EntrySecretScanner` hook the daemon wires to the M85 scanner; the Drop Inbox gate fails closed before the rename and artifact ingest fills `SafetyReport` + advances `received → inspected`)

---

## 2. Build, Lint & Test Commands (Always Run Before Committing)

### Rust Daemon & Native Host
```bash
cargo test --workspace
cargo build --release --package braid-cli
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

## Icon Asset Single Source of Truth
- `docs/logo.png` (1024x1024 transparent PNG) is the raw logo mark used in README/docs.
- `docs/icons/{main,cockpit,cycle,alert}.png` (1024x1024 master artworks on `#0D1628`) are the single sources of truth for all macOS squircle icons (Raycast commands, Menu Bar, browser extension, Store listings, and `docs/icon-squircle.png` embedded in `crates/braid-cli/src/installer.rs` for `AppIcon.icns`).
- Run `pnpm icons:sync` (or `just icons`) after any change to `docs/icons/*.png`.

---

## 7. Release & Custom Banner Workflow

Every tagged release (`vX.Y.Z`) follows a strict 5-step sequence grounded in the full Git diff and commit history since the previous tag (`vPrev`):

1. **Audit `git log` & `git diff` Since `vPrev` and Write Complete English Release Notes First:**
   - Inspect the full commit log and diff stat from the latest tag (`vPrev`) to `HEAD` before writing anything:
     ```bash
     PREV_TAG=\$(git describe --tags --abbrev=0)
     git --no-pager log --oneline "\${PREV_TAG}..HEAD"
     git --no-pager diff --stat "\${PREV_TAG}..HEAD"
     ```
   - Draft the complete English Markdown release notes first (overview paragraph, categorized `### What's New in vX.Y.Z` bullets covering every user-facing feature, icon/UI change, dependency upgrade, and doc update, plus `**Compare:** vPrev...vX.Y.Z`).
2. **Generate the Google Stitch Banner Prompt from the Release Notes (Using Reference Logo & Consistent Style):**
   - Only after the release notes are finalized, write the Google Stitch prompt directly from those release highlights.
   - Always attach/reference **`docs/logo.png`** (or `docs/icon-squircle.png`) and enforce the exact same visual language across all `docs/releases/banner-v*.png` banners: deep obsidian-navy background (`#0D1628`), subtle technical grid/ambient glow, the 3D braided infinity knot mark with coral-to-cyan specular highlights, high-contrast `RELEASE vX.Y.Z` badge, and glassmorphic feature pills.
3. **Auto-Import & Rename Banner via Apple Vision OCR (`./scripts/import-release-banner.sh`):**
   - Download the generated PNG from Google Stitch to `~/Downloads` and run `./scripts/import-release-banner.sh` — it uses macOS Apple Vision OCR (`VNRecognizeTextRequest` via Swift) to detect the `vX.Y.Z` version string inside the image and automatically moves/renames it to `docs/releases/banner-vX.Y.Z.png`.
   - Update the version badge in `README.md` (`vX.Y.Z`) and commit both `docs/releases/banner-vX.Y.Z.png` and `README.md` on `main`.
4. **Tag & Trigger CI Release Builds (`.github/workflows/release.yml`):**
   - Push the tag (`git tag vX.Y.Z && git push origin vX.Y.Z`) to trigger `.github/workflows/release.yml` on `macos-latest`, which runs `cargo test --workspace`, builds `braid-macos-universal` (`arm64` + `x86_64` via `lipo`) + `.sha256`, packages the Chromium MV3 and Firefox MV2 ZIPs, and creates the GitHub Release via `softprops/action-gh-release`.
5. **Update the Published GitHub Release with Banner & Final Notes:**
   - Once the CI release job publishes `vX.Y.Z`, immediately update the GitHub Release title (`ContextBraid vX.Y.Z — <Headline>`) and body via `gh release edit vX.Y.Z` (or the GitHub UI) so the Stitch banner (`![ContextBraid vX.Y.Z Release Banner](https://jsdelivr.net)`) and the complete English Markdown release notes from Step 1 are live on the release page.
