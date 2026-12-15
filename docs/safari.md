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

## The Xcode container (T1) — macOS-runner steps

T1's build half lives where the toolchain lives. The `safari` manifest target
(`packages/extension/src/core/manifest_targets.ts`, MV2 — the converter's default
shape, permissions minus `webRequest`/`downloads`) is kept in-repo; the app
container is generated once and committed:

```sh
pnpm --filter @context-braid/extension build        # the WXT output Safari shares
xcrun safari-web-extension-converter --project-location safari-app \
  --app-name ContextBraid --bundle-identifier com.contextbraid.safari \
  --no-open .output/chrome-mv3
# commit the generated project; native messaging bridges through the app's
# App Group + the daemon's UDS socket (the braid-host framing is unchanged)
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
  guard), adapter conformance surface (unforked), the Rust gate/service
  integration tests over the scripted source, the criterion bench, the demo, and
  `codegen --check` over the schema projection.
- macOS runner (follow-up, same shape as M61's T4 deviation): the on-device
  matrix — `xcrun` container build, Safari load, per-site prompts, and A1's
  Gemini/ChatGPT/Claude focus measurements on current macOS. The M46 registry
  entry (`safari` → `com.apple.Safari`) makes the app a first-class focus target
  for that runner.
