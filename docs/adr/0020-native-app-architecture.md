# ADR 0020 — Native app architecture

- **Status:** Accepted (M89, `docs/milestones/M89.md`)
- **Decides:** how the native macOS experience is built, how it relates to
  the daemon, Raycast and the CLI, and what M90 (`docs/milestones/M90.md`)
  scaffolds and M92–M120 build on.
- **Grounded in:** the shipped v0.2.0 helper bundle
  (`crates/braid-cli/src/installer/engine.rs` builds
  `ContextBraid.app/Contents/MacOS/braid` plus the launchd plist that
  AGENTS.md §3 documents — today that bundle exists only so
  notifications have an app identity), the protocol v2 server and peer
  credentials (M7/M9), the local API and generated SDKs (M198), the
  schema projections that already reserve Swift artifacts
  (`schema/generated/ErrorCodes.swift` — "Swift enum for the M90 app"),
  and the M21/M22 signing train (`.github/workflows/release.yml`:
  `macos-latest`, Developer ID `codesign --options runtime`, notarytool).

## Context

Phase D (`ROADMAP.md` §7) replaces "Raycast is the product shell" with
"many front-ends, one brain": a menu bar app, cockpit, settings,
permissions center and widgets that are clients of the daemon, not a
second brain. Permissions (Accessibility, Screen Recording,
Notifications), login items, updates and a polished menu bar all work
best from a properly signed, native app; a hidden helper `.app` that
only shows notifications cannot host a cockpit UI, a settings window or
SMAppService supervision.

The daemon side is ready for a second first-class client: protocol v2
with subscription deltas (M7/M8) and the local API with OpenAPI +
generated SDKs (M198) already serve Raycast (M101–M105), the CLI (M19)
and MCP (M196) over the same socket with role-scoped capabilities (M9),
and the event-streaming seam (M199) gives a native push path
(`GET /v1/events` SSE / `braid events --follow` NDJSON) so the app does
not need a private protocol. What does not exist yet is any Swift
artifact beyond the generated `ErrorCodes.swift` — no Xcode project, no
Swift client package, no app target.

## Decision

1. **SwiftUI/AppKit thin client over the existing socket.** The app is
   a pure protocol-v2 / local-API client: it renders daemon state, sends
   actions, and never owns session truth, git logic or policy. All
   platform sensing stays in `braid-platform` behind the daemon; the app
   holds no AX/Screen Recording TCC grant of its own (INV-09: the
   permission manager (M60/M97) grants are daemon-owned, so the app
   cannot double-prompt). UI response and rendering budgets (ROADMAP §6:
   app RSS < 80 MB, idle CPU < 0.3 %, cold start < 500 ms, popover open
   < 100 ms) are enforced by the M128 gate, not by "the app is native".
2. **Process model: the daemon remains a separate supervised helper**
   (M89 T2, D-05). The app registers the daemon as a login item via
   SMAppService (M91) and reconnects with the same reconnect/backoff
   contract Raycast uses; a UI crash or restart never takes the daemon,
   the CLI or the extension down. The app speaks the same protocol v2
   with the `app` role's capability set (M9 role-scoped capabilities —
   extension < plugin < cli/app/raycast), so no client is trusted more
   than its scope.
3. **Minimum OS support: macOS 14 Sonoma.** Rationale: SwiftUI
   `@Observable` and the mature `MenuBarExtra`/Settings-window APIs that
   the cockpit (M93), menu bar (M92) and settings (M96) need are
   Sonoma-stable; WidgetKit and App Intents are long past their 11/12
   debuts; the daemon already targets "current macOS" (M61). This is a
   floor, not a cap: minor-version-gated APIs are gated at compile time
   (`#available`), never by silently dropping features. Verified against
   the real runner images when M90 lands — if the CI macOS image ships a
   different floor, the floor moves with an ADR note, not silently.
4. **SwiftUI/AppKit boundary.** SwiftUI owns declarative surfaces: menu
   bar extra, popover cockpit, session detail, settings, onboarding,
   empty/error states. AppKit is the escape hatch for what SwiftUI does
   not expose in Sonoma: window/tab drag behaviors, the accessibility
   glue that VoiceOver testing (M120) demands, and any `NSWorkspace`
   interaction the app genuinely cannot delegate to the daemon. The
   default is SwiftUI; reaching for AppKit requires a one-line comment
   naming the SwiftUI gap.
5. **Module layout and build tooling** (M89 T3): `apps/ContextBraid/`
   (Xcode project: the targets below) and `packages/swift-client/`
   (SwiftPM package — the Swift twin of `packages/` TypeScript clients).
   The Swift client wraps protocol v2 types and the local API; generated
   code comes from the schema pipeline (`schema/generated/` — Swift
   error codes are already projected there, and the M198 api-diff gate
   is the drift alarm the client's generated layer hangs off). Build:
   SwiftPM for the package, `xcodebuild` for the project; CI gains a
   macOS job running `swift test` on the client and `xcodebuild test`
   on the app targets (the release runner already builds macOS binaries).
6. **Signing flow** (M89 T3): reuse the M21/M22 train unchanged —
   Developer ID Application identity, hardened runtime, notarization via
   notarytool, EdDSA-signed auto-update feed (M22). The app bundle
   replaces the installer's notification-only helper for notification
   delivery in Phase D (M111), and `braid install` (M20 installer 2.0)
   learns to install/stage the app instead of the bare helper. Identity
   and TCC stability were the whole point of D-08 — ad-hoc signing that
   resets permissions stays dead.
7. **Raycast stays a first-class client** (M89 A3, D-06). The native app
   is the default shell for signed-in daily use, but Raycast is not
   demoted: it keeps shipping on the same protocol (M101–M105 landed on
   the shared client), the Store compliance track (M106) continues, and
   no app-only capability is added to the daemon that Raycast cannot
   express — capability parity is checked at the M130 gate.

### App targets

The M90 skeleton plan lists these targets with their entitlements (bundle
IDs under the existing `com.contextbraid` namespace the
daemon plist already uses):

| Target | Bundle id | Purpose | Entitlements |
|---|---|---|---|
| Main app (`ContextBraid.app`) | `com.contextbraid.app` | Menu bar, cockpit, palette, settings, permissions center | Developer ID + hardened runtime; **no App Sandbox** (the app mediates TCC-adjacent surfaces — Focus filters, login item, Keychain-held tokens via M74 — and sandboxing would invalidate the daemon's existing TCC identity); Keychain access groups for credentials |
| Safari Web Extension | `com.contextbraid.app.Extension` | Safari sensing parity with the Chromium/Firefox extensions (M48's registry-driven adapters) | App Sandbox (Safari extension containers) + Safari web-extension packaging; native messaging through Safari's app-extension bridge, not the `braid-host` stdio shim |
| Widgets | `com.contextbraid.app.widgets` | Dashboard glanceables (session states, attention count) | App Sandbox + App Group `group.com.contextbraid` (the app publishes a snapshot cache the widget timeline reads; widgets never open the socket themselves) |
| Intents (App Intents) | in-app (no separate bundle) | Spotlight/Shortcuts actions (M99 URL scheme and App Intents) | none beyond the host app — App Intents run in-process |

Entitlement rows are the *maximum* set (INV-09: least privilege — a
target that stops needing a row loses it); each row's necessity is
re-argued at M90 review, not inherited.

## Trade-offs

The T1 options comparison, evaluated on the plan's axes:

| Option | Startup / memory | Permission & TCC UX | Accessibility | Maintenance cost for AI-agent contributors | Verdict |
|---|---|---|---|---|---|
| **SwiftUI/AppKit thin client** (chosen) | Native cold start (< 500 ms budget, ROADMAP §6); RSS < 80 MB achievable | Best: SMAppService login item, native permission prompts, one TCC identity, no helper-app hacks | SwiftUI + VoiceOver auditing (M120), native keyboard handling | New language/toolchain in a Rust repo, but thin: the client renders protocol state and the schema pipeline already generates Swift (`ErrorCodes.swift`); UI contributors need app-level Swift only | **Accepted** |
| UniFFI-embedded Rust core (app links the daemon's libraries) | Fast start; memory shared with UI process | Permission UX lives in-process — a UI crash takes state down; login-item/supervision story contradicts M91 | Possible but fights SwiftUI lifecycles from Rust | Highest: contributors must cross FFI for every feature; two release trains coupled per commit | Rejected |
| Tauri/Electron shell | Web-tier startup; Electron RSS alone breaks the 80 MB budget | WebViews outside AppKit lose native permission prompts; store/notarization story complicated (D-08 bans Electron) | Web a11y ≠ VoiceOver-native; M120 bar hard to meet | Lowest new-language cost, but the roadmap's non-goal ("no Electron") exists because the product promise is native polish | Rejected |

The thin client costs the most contributor ramp-up for one component
(the app) and buys back: one brain (INV-15 honest state is decided once,
in the daemon), a permission surface that survives UI crashes, and a
protocol the ecosystem (Raycast/CLI/MCP/plugins) already speaks.

## Rollback plan

The app is additive, so rollback is structural, not surgical:

1. The daemon, protocol v2, local API and every other client keep
   working unchanged — the app consumes them, nothing consumes the app.
   Killing `apps/` and `packages/swift-client/` (a single subtree
   revert) restores today's world: Raycast as shell, CLI for
   scripting, the installer helper for notifications.
2. Before M92 ships the menu bar, the app is registered as a login item
   **only after** the user opts in during onboarding (M119); disabling
   the login item (System Settings → General → Login Items, or
   `SMAppService` unregister from the app's settings) removes the app
   from the boot path while the daemon stays supervised by the existing
   launchd plist.
3. The installer (M20) keeps staging the notification-only helper until
   M111 flips delivery to the app; flipping back is a config default
   (`notify.delivery = helper`), not a reinstall.
4. Gate guard: M130 (native app gate) certifies before any Raycast
   capability is allowed to regress; if the app must ship broken, the
   rollback is the subtree revert — no data migration exists to undo
   (the app persists nothing beyond the app-group snapshot cache, which
   is disposable by definition).

## Consequences

- M90 gains an exact scaffold spec: project + four targets with the
  entitlement table above, the SwiftPM client, and the macOS CI job.
- The notification helper's role shrinks to a Phase-D transitional
  artifact; M111 owns its retirement.
- The schema pipeline owns one more consumer: Swift projections join
  TypeScript/Python in the generated set, and the `api-diff --check`
  gate keeps them honest.
- CI gains a required macOS leg for app targets (phase-D gate input);
  the Linux rust gate stays the platform-independent subset, per the
  CI header comment.
- VoiceOver/keyboard work has a named enforcement surface (SwiftUI
  semantics + AppKit escape hatch), so M120 audits views, not FFI
  bridges.
