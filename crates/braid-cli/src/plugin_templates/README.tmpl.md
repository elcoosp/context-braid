# {{PLUGIN_ID}} — a ContextBraid plugin

Scaffolded by `braid plugin new` (`docs/milestones/M203.md` T1). The
plugin declares one action, `echo`, and speaks the M202 host protocol
through a shipped SDK.

## Layout

- `manifest.json` — the M202 plugin manifest: identity, entry point,
  **declared capabilities** (events/actions/network hosts/write dirs —
  the host denies anything undeclared, A2) and the resource limits.
- `README.md` — this file.

## Build & test (the A1 path)

1. `{{BUILD_STEP}}`
2. `braid plugin dev .` — drives the child through the conformance gate
   (T4 handshake, one action round trip, the unknown-method error
   shape). With `--watch`, dev mode re-runs the gate on every source
   change (hot-reload, T1).
3. `braid plugin test .` — conformance **and** security linting (A2).
4. `braid plugin pack .` — the distributable `.cbplugin` archive with
   `CONTENTS.sha256` (add `--sign-key <64 hex>` for an EdDSA-signed
   manifest, T3).

## Declaring more

Every capability you add to `manifest.json` must match a handler you
implement (see the SDK docs in `docs/plugins/sdk.md`); the host denies
undeclared requests before your process is ever contacted.
