# Entitlements — ContextBraid release signing (M21)

> **M21 A3** (`docs/milestones/M21.md`): "Entitlements list is minimal and
> justified in `docs/security/entitlements.md`."

Every release artifact — the `ContextBraid.app` bundle, the `braid` CLI
helper and the `braid-host` native-messaging host — is signed with the
**hardened runtime** and the **empty entitlements set** below. The plist is
emitted by `braid_cli::installer::signing::entitlements_plist` and pinned
byte-for-byte by `crates/braid-cli/tests/release_signing.rs`, so the code
cannot drift from this justification.

## The entitlements file

The complete file (exactly what
`braid_cli::installer::signing::entitlements_plist` emits and what CI
passes to `codesign --entitlements`):

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
  <dict/>
</plist>
```

## Justification: why the list is empty

| Capability | How it is granted | Why no entitlement |
|---|---|---|
| Accessibility (AX window/focus control) | TCC prompt (`AXIsProcessTrusted`), managed by the M60 permission manager | Accessibility is a TCC permission, not a codesign entitlement; hardened-runtime binaries use it without one. |
| Screen Recording (window thumbnails) | TCC prompt (`CGPreflightScreenCaptureAccess`) | Same — a TCC grant, not an entitlement. |
| Notifications | `UNUserNotificationCenter` with the bundle identifier | Requires a stable signed bundle id (M21 T2), not an entitlement. |
| Unix-socket IPC (private run dir) | File-system permissions (INV-10: 0700 directories, peer credentials) | No entitlement applies; the sandbox profile is not used. |
| Git operations | `gix` library calls on user-readable repositories | No entitlement applies. |

## What is deliberately absent

- **`com.apple.security.get-task-allow`** — the debug entitlement is never
  present in release builds; it would defeat the hardened runtime.
- **`com.apple.security.cs.allow-jit` / `allow-unsigned-executable-memory`** —
  no JIT, no plugin WASM in-process (D-13: plugins are out-of-process).
- **App Sandbox** (`com.apple.security.app-sandbox`) — the daemon runs as a
  launchd agent outside the App Store (D-08: Developer ID + notarization,
  not MAS); sandboxing it would break worktree/git access without adding
  security over the 0700 private run directory (INV-10).
- **`com.apple.security.cs.disable-library-validation`** — not needed; all
  linked libraries are first-party or statically linked.

## CI wiring

`.github/workflows/release.yml` signs each artifact with
`codesign --options runtime --entitlements <this plist> --sign "$IDENTITY"`
(the argument construction lives in
`braid_cli::installer::signing::release_sign_args`) and then runs
`cargo xtask release-verify` — the post-build step that **fails on
unsigned or ad-hoc output** (M21 T4) — before notarization and stapling.
