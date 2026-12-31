# Authoring agent-site adapters (adapter.json v1)

> M33 (`docs/milestones/M33.md`) · Applies to `format: "context-braid/adapter"`, `formatVersion: 1` ·
> Schema: [`packages/adapters/schema/adapter.v1.json`](../../packages/adapters/schema/adapter.v1.json) ·
> Decision record: [ADR 0010](../adr/0010-declarative-agent-site-adapters.md)

An adapter tells ContextBraid how to recognise one AI-agent web product and how to read its
state, conversation identity and artifacts. **Adapters are data, not code** (decision D-07,
invariant INV-11): everything in an adapter is interpreted structurally by the extension
runtime (M34); there is no JavaScript inside an adapter, and the validator rejects any field
outside the v1 whitelist, so a hostile or stale adapter can at worst mislabel a page — never
execute anything.

## Quick start

1. Copy `packages/adapters/src/adapters/deepseek.adapter.json` (the smallest bundled one) and
   change `id`, `name`, `urls` and the selectors.
2. Validate and lint it:

   ```bash
   pnpm adapter:lint                     # lints every bundled adapter
   node packages/adapters/scripts/adapter-lint.mts path/to/your/dir
   pnpm --filter @context-braid/adapters test
   ```

3. The manifest must pass `validateAdapter` (structure) with zero issues and `lintAdapter`
   (quality) with zero **error** findings — warnings are reported but tolerated.

## Top-level fields

| Field | Required | Purpose |
|---|---|---|
| `format` / `formatVersion` | ✅ | Literal `context-braid/adapter` / `1`. |
| `id` | ✅ | Canonical platform id, kebab-case (`zai`, `qwen`, `google-fr`). |
| `name` | ✅ | Human-readable product name. |
| `urls` | ✅ | 1–16 Chrome **match patterns**, https-only, host wildcard only as the leftmost label (`https://*.z.ai/*`), plus optional `pathRules` regexes. |
| `capabilities` | ✅ | Subset of `dom-state`, `zip-download`, `network-signals`, `conversation-id`, `streaming`. |
| `signals` | ✅ | 1–64 prioritized status rules (below). |
| `conversation` | — | Conversation `id`/`title` extraction and `promptSelectors`. |
| `artifacts` | ✅ | ZIP download `downloadSelectors`, `urlRules`, `allowedDownloadHosts`, SPA `pathDenyPrefixes`. |
| `health` | ✅ | 1–32 self-checks; the selector-rot canaries (M37) consume them. |
| `permissions` | — | `hostPermissions` and private-API disclosure. |
| `hooks` | — | Signed hook declarations — must stay empty for bundled adapters (A1). |
| `i18n` | ✅ | `displayName` plus an optional `displayNameNote`. |
| `ownership` | ✅¹ | M205 T2 — `{ maintainer, since }`: who maintains the adapter and the shipped version it landed in. |
| `deprecated` | — | M205 T2 — `{ since, reason, successor? }`: the deprecation record for a retired adapter. |

¹ Required by the M205 contribution gate (`cargo run -p xtask -- adapter-conformance`); the structural
validator (M33) checks its shape.

## Signals and the condition expression

Every signal is `{ id, priority (0..1000), status?, when }`. When several `when` conditions
hold, the **highest priority wins**; the bundled adapters use the bands `900` (captcha /
attention), `700` (visible working state), `600` (network generation signal).

`when` is a restricted condition expression (M33 T2) — combinators `all` / `any` / `not` and
six atom kinds, nothing else:

| Atom | Fields | Reads |
|---|---|---|
| `dom` | `selector`, `state?` (`exists`/`visible`/`missing`) | DOM presence/visibility |
| `url` | `part?` (`href`/`host`/`path`), `matches` | page URL regex |
| `title` | `contains` | document title |
| `network` | `urlContains`, `method?` (`GET`/`POST`) | requests seen in the page |
| `visibility` | `state` (`hidden`/`background`/`visible`) | tab visibility |
| `text` | `selector`, `contains` | element text |

Caps enforced by the validator: depth ≤ 8, ≤ 64 nodes, selectors ≤ 300 chars, regexes ≤ 200
chars. There is deliberately **no evaluator** in this package — the M34 runtime interprets
conditions, and nothing unlisted can ever reach it (INV-11).

## Selectors — the A2 contract

The linter rejects selectors that are **too broad**: the universal selector `*`, bare element
selectors (`div`, `span`, `button`, …) and universal segments (`div > *`). Broad selectors
match vendor-agnostic DOM, rot silently and produce false captures; anchor on classes,
attributes, ids or ARIA instead. The same rule applies to download selectors, health-check
selectors, conversation selectors and DOM atoms inside signals.

## Health checks

Every adapter ships at least one `health.checks` entry (A2): a selector that the page is
known to render, plus `expect: present|missing`. When a check fails in production the
adapter is marked unhealthy and the platform registry can quarantine it (M37). Ground the
check on the same anchors the adapter already relies on — e.g. the user-prompt bubble.

## Selector rot and canaries (M37)

The M34 runtime evaluates the `health.checks` canaries on every tick and rolls them into
`adapter_health: ok | degraded | blind`, which rides on the tab payload to the daemon and the
UIs (a blind adapter is never presented as idle — INV-15). Blind time per adapter is counted
by the daemon (`adapter.blind_time_ms` metric, M37 T4). When an adapter rots on its real
landing page, the nightly canary job (`scripts/canary-check.mjs`,
`.github/workflows/nightly-canary.yml`) detects it and opens a GitHub issue (A3); the UIs
offer a "Copy Broken-Adapter Report" action whose sanitized fixture provably contains no
user prompts (A2). Ground canary selectors on anchors the product renders on login-free
pages too, so the nightly job can actually observe them.

## Private-API use

Private-API probing is opt-in and must carry a written `justification`
(`permissions.privateApi.used: true`); the linter rejects an unjustified declaration. The
bundled `zai` adapter documents the M0 H-012 precedent. Untrusted responses are data
(INV-11) — never executed, never followed as instructions.

## Hook escape hatch

`hooks` declares an out-of-repository TypeScript module plus a `sha256` integrity hash and a
`reason`; the M34 runtime verifies the hash before loading anything. It exists for hard cases
only — the five current platforms are all expressible without it (A1), and bundled adapters
must keep `hooks` empty.

## Machine-readable schema

`schema/adapter.v1.json` (draft 2020-12) is the canonical contract for external tooling —
editor plugins, the xtask codegen and the M34 runtime. The TS validator in
`packages/adapters/src/validate.ts` implements the same rules; the bundled corpus is tested
against both (see `src/bundled.test.ts`, which pins M33 A1).

## Community contribution pipeline (M205)

The contribution pipeline (`docs/milestones/M205.md` T1) validates a community adapter PR
fully by automation — no maintainer manual testing is needed to know whether a PR is
complete. `cargo run -p xtask -- adapter-conformance` checks every bundled adapter for:

- **Fixture corpus** — the M26 manifest (`packages/extension/tests/fixtures/manifest.json`)
  pins **≥ 5 states** per platform; an adapter without its capture corpus fails.
- **Health canaries** — `health.checks` needs ≥ 1 selector check (the M37 rot detection).
- **Ownership metadata** — `ownership: { maintainer, since }` (T2), and a `.github/CODEOWNERS`
  rule that covers the adapter's path so review is routable.
- **Performance budgets** (INV-16) — the manifest stays within 64 KiB and 96 `selector`
  occurrences, the content-script evaluation surface.
- **Deprecation policy** (T2) — a `deprecated` record carries `since`, a non-empty `reason`
  and, when set, a `successor` naming a different existing adapter.

The command exits non-zero on any error finding and writes a pass/fail Markdown report
(`--report <file>`) that the CI job posts as the PR artifact. Deprecation status is surfaced
on the public dashboard.

The dashboard (`docs/adapters/health.md`, T3) is generated by
`cargo run -p xtask -- adapter-health` and refreshed nightly by the canary workflow (A2);
`adapter-health --check` fails when the committed dashboard is stale.
