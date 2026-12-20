# safari-app — the ContextBraid Safari Web Extension container (M48 T1)

This is the `safari-web-extension-converter`-shaped Xcode project
(`docs/safari.md`, `docs/milestones/M48.md` **T1**), kept in-repo: the
converter runs once on macOS and its output is committed, so every
platform edits the same artifact the Mac CI builds.

## Layout (the converter's shape)

| Path | Target | What it is |
| --- | --- | --- |
| `ContextBraid/` | `ContextBraid` (`com.contextbraid.safari`) | The containing app — an `LSUIElement` agent app whose job is distribution (T4: Developer ID bundle) and the App Group identity (`group.com.contextbraid`, ADR 0020) |
| `ContextBraid Extension/` | `ContextBraid Extension` (`com.contextbraid.safari.Extension`) | The Safari Web Extension target: `SafariWebExtensionHandler` + the native-messaging bridge |
| `ContextBraid Extension/Bridge/` | — | `EnvelopeBridge.swift` (the v1↔v2 catalogue, mirrored from `crates/braid-host/src/host_link/envelope.rs`) and `DaemonLink.swift` (the App Group rendezvous → `AF_UNIX` client) |
| `ContextBraid Extension/www/` | — | The shared WXT `safari-mv2` build output, synced by `Scripts/sync-extension-resources.sh` (never hand-edited) |
| `ContextBraid ExtensionTests/` | `ContextBraidExtensionTests` | XCTest: the envelope golden vectors (locked to the Rust tests) + a real AF_UNIX transport round trip |

## The bridge (T1's native-messaging half)

```
browser.runtime.sendNativeMessage          (packages/extension/src/core/safari_message_link.ts)
  → SafariWebExtensionHandler              (this container's extension process)
    → EnvelopeBridge.wrap                  (v1 payload → v2 catalogue envelope)
    → DaemonLink.readAppGroupEndpoint      (group.com.contextbraid/daemon.endpoint)
    → AF_UNIX socket, newline-delimited v2 (the daemon's 0600 socket, braid-host framing unchanged)
  ← EnvelopeBridge.unwrap                  (v2 reply → the v1 ack the AckLink resolves)
```

The rendezvous file the link reads is published by the daemon
(`crates/braid-daemon/src/app_group.rs`); the error mapping is the
braid-host `E`-code catalogue — failures answer locally, never a
fabricated ack (H-062, INV-15).

## Build & test (macOS)

```sh
pnpm install
pnpm --filter @context-braid/extension build:safari   # the shared WXT output
./safari-app/Scripts/sync-extension-resources.sh
xcodebuild -project safari-app/ContextBraid.xcodeproj \
  -scheme 'ContextBraid Extension' -destination 'platform=macOS' \
  CODE_SIGNING_ALLOWED=NO test
```

CI runs exactly this on every PR (`.github/workflows/ci.yml`, the
`safari-container` job). On a signed dev machine, load the built app in
Safari (Develop → Web Extensions) for the on-device matrix — that matrix
(A1: Gemini/ChatGPT/Claude focus tracking in Safari) stays the
macOS-runner follow-up documented in `docs/safari.md`.

## Entitlements (INV-09 least privilege)

Both targets carry exactly one entitlement row: the App Group. The app
has **no** App Sandbox (ADR 0020: it is the TCC-adjacent identity
surface), the extension is sandboxed by the extension platform. A target
that stops needing a row loses it.
