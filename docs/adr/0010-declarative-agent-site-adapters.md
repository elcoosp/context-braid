# ADR 0010 — Declarative agent-site adapters: data-only recognition for every vendor

- **Status:** Accepted (M33 T4, December 2026)
- **Deciders:** sensing/perception maintainers
- **Context milestone:** [M33](../milestones/M33.md) · **Implemented by:** [M34](../milestones/M34.md) (content-script runtime), [M35](../milestones/M35.md) (registry), [M36](../milestones/M36.md) (port wave)

## Context

Vendor knowledge — which host is an agent, which selectors mean "working", where the ZIP
artifact surfaces — is spread across hard-coded TypeScript: `packages/extension/src/core/extractor.ts`
(`DEFAULT_RULES`, obfuscated classes like `.VndcI`), `entrypoints/background/index.ts`
(z.ai private-API probing, Qwen/Google URL fragments, 30-second throttle heuristics),
`core/origins.ts` (match patterns), the Raycast `detectRole` and the Rust
`detect_platform_label`. Every vendor UI change is a code change with a review, a release and
a store-update cycle, and none of it is testable without the extension build.

The roadmap fixes the direction (decision D-07): *declarative, data-only adapters with health
checks; code hooks only by exception*. Chrome Web Store policy additionally treats remotely
fetched executable code as a violation — so the adapter format must make "adapters are data"
structurally verifiable, not a convention.

## Decision

1. **One data format, `adapter.json` v1**, specified by
   `packages/adapters/schema/adapter.v1.json` (draft 2020-12) and documented in
   [`docs/adapters/authoring.md`](../adapters/authoring.md): `id`, `name`, `urls[]`
   (https-only match patterns + path rules), `capabilities`, `signals` (DOM / network /
   title / visibility rules with 0..1000 priorities), `conversation` (id/title extraction),
   `artifacts` (selectors, URL rules, allowed download hosts, SPA deny prefixes), `health`
   (self-checks), `permissions` (host permissions, private-API disclosure) and `i18n` hints.
2. **A restricted expression language for signals** — combinators (`all`/`any`/`not`) and six
   whitelisted atoms (`dom`, `url`, `title`, `network`, `visibility`, `text`) with structural
   caps (depth ≤ 8, ≤ 64 nodes). No arbitrary code, no eval: the validator rejects every
   field outside the whitelist, so a stale or hostile adapter can only mislabel a page, never
   run anything (INV-11).
3. **A validator + linter, not goodwill** (`pnpm adapter:lint`): the validator enforces the
   v1 shape; the linter rejects too-broad selectors (`*`, `div`) and adapters without health
   checks (A2), demands justification for private-API use and warns on unrelated download
   hosts. The five current platforms (plus the `google-fr` variant) ship as bundled
   prototypes that pass both — proving A1 expressibility without hooks ahead of the M36
   port wave.
4. **Signed hook escape hatch, declared but empty:** `hooks[]` carries a module name, a
   `sha256` integrity hash and a reason; the M34 runtime verifies the hash before loading
   anything. This satisfies the Chrome Web Store remote-code rule: the *only* code an
   adapter can reference is pre-declared, hash-pinned and reviewed. Bundled adapters keep
   `hooks` empty.

## Consequences

- Vendor updates become data-only PRs validated by `pnpm adapter:lint` + the fixture corpus
  (M26), reviewable without rebuilding the extension; the M35 registry becomes the single
  distribution point.
- The extension's hard-coded `DEFAULT_RULES` and background URL heuristics become *one
  client* of the format: M34 replaces their call sites and M36 ports all platforms, after
  which extractor.ts's vendor tables are deleted rather than extended.
- Signal priorities (900 attention / 700 working / 600 network) replace the extractor's
  implicit evaluation order; the first M34 milestone must keep the two equivalent.
- The validator caps (≤ 64 signals, ≤ 16 URLs, bounded expressions) bound every consumer's
  cost — no adapter can make the content script unbounded (INV-13).
- Health checks give M37 its canaries: a failing check names the broken selector instead of
  leaving silent rot.

## Rejection notes

- **Plain CSS-file or regex-per-platform maps** (no schema): rejected — drifts exactly like
  today's hard-coded tables, and nothing can validate or lint them.
- **Full JS hooks by default** (the Raycast-scriptmodel): rejected — violates D-07 and the
  Chrome Web Store remote-code policy; the signed, hash-pinned declaration keeps the escape
  hatch reviewable without making it the norm.
- **WASM adapters**: rejected for v1 — toolchain cost, review burden and binary blobs in a
  data pipeline for no present need; revisit only if the expression language meets a wall
  (tracked for M34 risks).
- **Hosting adapters remotely by default**: rejected — adapters ship with the extension and
  the registry (M35) stays a local-first, opt-in fetch (INV-08); remote-only distribution
  would couple recognition to a network destination.
