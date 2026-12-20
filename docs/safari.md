# Safari — Web Extension support (M48)

`docs/milestones/M48.md` ships ContextBraid's sensing in Safari. This note is the
portable half of the milestone in-repo: what the build produces, what the daemon does,
what degrades and why, and the exact macOS-runner steps the portable environment cannot
execute (kept as follow-ups, M61-style).

## What Safari can do (the capability profile)

Safari's WebKit extension host ships no `webRequest` observation and no `downloads`
API. The M48 risk row pins the design — *"API gaps → degrade features per capability
flags instead of forking adapter logic"* — so the extension resolves one capability
profile per browser identity (`packages/extension/src/core/browser_capabilities.ts`):

| Capability | Chromium family | Firefox | Safari |
| --- | --- | --- | --- |
| Status tracking (sensing + reporting) | ✓ | ✓ | ✓ |
| `webRequest` turn markers (M40 streaming) | ✓ | ✓ | ✗ (DOM evidence only) |
| Direct-URL ZIP capture (`browser.downloads`) | ✓ | ✓ | ✗ |
| Declared-button ZIP capture (page click) | ✓ | ✓ | ✓ |
| Daemon-assisted ZIP capture (`zip_fetch`) | opt-out | opt-out | ✓ |
| Per-site permission prompts (M45) | ✓ | ✓ | ✓ |
| Notifications | ✓ | ✓ | ✓ |

The same matrix renders in-app (extension options → *Browser support*) from
`BROWSER_SUPPORT_MATRIX`, localized in all 7 locales (M48 A2).

## ZIP handling on Safari (T3)

A direct-URL artifact on Safari rides the **daemon-assisted fetch**
(`artifact.zip_fetch`, the M51 ack link): the daemon re-validates everything
peer-side — https-only, no credentials in the URL, the requested platform's registry
hosts (H-044 suffix semantics), and the daemon-owned `auto_download_zip` consent flag
(off by default, M108) — then lands the archive through the one M133
`DownloadManager` pipeline (streamed `.part`, 512 MiB cap, incremental SHA-256, the
M134 inspection gate, the macOS quarantine attribute, atomic rename). A redelivered
request is answered `already_fetched` (INV-14); every decline is an honest result the
worker logs (`capture_skipped`, INV-15). See `PRIVACY.md` § "Daemon-assisted artifact
fetch (M48)".

Button-declared captures keep working unchanged: the page-click transport clicks the
page's own download buttons and Safari handles the download natively.

**Limitation:** vendor CDN hosts outside the platform's registry entry (a signed
asset URL that does not resolve under the platform's declared hosts) are refused by
the allow-list (`host_not_allowed`). Those artifacts stay available through the page
button; widening the allow-list is an adapter-corpus decision (`allowedDownloadHosts`
compiled per platform), not a runtime hole.

## The Xcode container (T1) — committed in-repo

T1's build half lives where the toolchain lives — and now lives in the
repo: `safari-app/` is the committed, converter-shaped Xcode project
(`ContextBraid.app` + `ContextBraid Extension.appex`, bundle ids
`com.contextbraid.safari` / `com.contextbraid.safari.Extension`, the one
App Group entitlement `group.com.contextbraid`). The Swift handler
(`SafariWebExtensionHandler`) wraps each `sendNativeMessage` into a v2
envelope (`Bridge/EnvelopeBridge.swift`, the golden vectors locked to
`crates/braid-host`'s tests) and rides the daemon-published rendezvous
(`crates/braid-daemon/src/app_group.rs` writes
`daemon.endpoint` into the container) over an `AF_UNIX` socket with the
braid-host framing unchanged (`Bridge/DaemonLink.swift`). The extension
side picks this transport via the capability profile
(`nativePort: false` → `safari_message_link.ts`).

The shared WXT output feeds the container: `build:safari` produces
`.output/safari-mv2`, `Scripts/sync-extension-resources.sh` copies it
into the extension target's `www/`, and the CI `safari-container` job
(macOS) builds and tests the project on every PR:

```sh
pnpm --filter @context-braid/extension build:safari   # the WXT output Safari shares
./safari-app/Scripts/sync-extension-resources.sh
xcodebuild -project safari-app/ContextBraid.xcodeproj \
  -scheme 'ContextBraid Extension' -destination 'platform=macOS' \
  CODE_SIGNING_ALLOWED=NO CODE_SIGN_IDENTITY="" test
```

(The original one-shot converter command is preserved for provenance —
the committed project is that output, hand-finished to the repo's
entitlement table:)

```sh
xcrun safari-web-extension-converter --project-location safari-app \
  --app-name ContextBraid --bundle-identifier com.contextbraid.safari \
  --no-open .output/chrome-mv3
```

## Distribution (T4)

- **Primary:** Developer ID–signed and notarized app container (the same D-08
  release train as the daemon binary); the extension resource bundle is built by
  WXT and embedded by the Xcode target above.
- **Evaluated, deferred:** Mac App Store distribution of the container app only —
  re-evaluate with the M167 distribution-channels work; the extension itself is
  never store-distributed (Safari extensions ship inside apps).

## Verification status

- Portable (this repo, CI): extension unit suite (capability profile, manifest
  target, ack-link fetch flow, MV3-restart exactly-once, chromium regression
  guard, the M48 T1 `SafariMessageLink`), adapter conformance surface
  (unforked), the Rust gate/service integration tests over the scripted
  source, the criterion bench, the demo, and `codegen --check` over the
  schema projection. The App Group rendezvous (`app_group.rs`) is pinned by
  `crates/braid-daemon/tests/safari_container.rs` (write/read/remove + a real
  `session.open` through the endpoint file) and the
  `safari_container_criterion` bench.
- macOS runner (CI): the `safari-container` job builds the committed
  container and runs the XCTest suite (envelope golden vectors + the real
  AF_UNIX transport round trip) on every PR.
- macOS runner (follow-up, same shape as M61's T4 deviation): the on-device
  matrix — Safari load, per-site prompts, and A1's Gemini/ChatGPT/Claude
  focus measurements on current macOS. The M46 registry entry
  (`safari` → `com.apple.Safari`) makes the app a first-class focus target
  for that runner, and the committed container is the bundle it loads.
