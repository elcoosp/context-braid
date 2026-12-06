# The agent-status state machine v2 (M38)

> Spec owner: `docs/milestones/M38.md` · Implemented twice from the shared
> vector file: TypeScript (`packages/extension/src/core/status_machine.ts`,
> extension half) and Rust (`crates/braid-model/src/status_machine/`, daemon
> revalidation half) · Shared vectors:
> `packages/testkit/src/vectors/agent-status-v2.json` — M38 A1: "Shared test
> vectors (≥ 80) pass in both implementations."

## Why

Before M38 the status precedence was implicit and split across three
layers: `markNetworkRequestEnd` overwrote any status with `idle`
(`background/index.ts`), `markNetworkRequestStart` forced `working`
without DOM confirmation, and the daemon applied a 1.2 s anti-glitch
window on top. The result was flapping: a burst of network events could
hide a `completed` turn or an attention state within one flush.

## States (T1 grammar)

`unknown, idle, working, needs_attention(kind), completed(kind)` with
kinds `captcha | login | rate_limit | error | approval` and
`response | artifact`. `unknown` is a first-class state: it means "no
fresh evidence of any kind", never a guess. On the v1 wire payload
(`TabContextPayload.status`) `unknown` projects to `idle` — the wire
contract from M5/M7 stays stable; the explicit unknown stays a
machine-level concept.

## Precedence and transition rules

Precedence: `needs_attention > working > completed > idle > unknown`.

1. **Attention always applies immediately.** Any source may raise it
   (kind defaults to `error` when the evidence carries none). It clears
   only on `dom`/`reported` evidence of a lower state **after** the hold
   window (`MIN_STABLE_MS`); `network`, `title`, `visibility` and
   `artifact` evidence never clear it, and it decays to `unknown` after
   300 s without fresh attention evidence.
2. **A2 — network never downgrades.** Network completion can never
   downgrade `completed` or `needs_attention` (the A2 quote is pinned by
   name in both implementations' test suites). Network evidence is always
   *recorded*, but onto `completed`/`needs_attention` it is never applied.
   Network `idle` likewise never leaves `working` on its own — that is
   the pre-M38 bug (`markNetworkRequestEnd` overwrote any status with
   `idle`); a `dom`/`reported` idle confirmation completes that
   transition.
3. **Working windows.** `dom`/`reported` working evidence is a confirmed
   episode; `network` working alone opens a *network-only* window that
   expires back to the last confirmed idle after `NETWORK_TTL_MS` (15 s)
   instead of faking activity. A confirmed episode decays to `unknown`
   when its evidence goes stale (`dom` 30 s, `reported` 180 s — the same
   window as the daemon's session TTL).
4. **Completed turns are first-class (T3).** `artifact` and
   `reported`/`dom` completion evidence set `completed(kind)` carrying
   the `turn_id` of the finished turn. Only a **new turn start**
   (confirmed working evidence), a **focus hold** longer than the
   configurable N (`completed_focus_clear_ms`, default 5 s), or the TTL
   decay (600 s) ends it. Repeated artifact evidence refreshes the TTL
   instead of restarting the turn.
5. **Idle.** `dom`/`reported`/`title` evidence confirms idle; when no
   source has fresh evidence within the reported window (180 s) idle
   decays to `unknown`.

## Hysteresis (A3)

A state younger than `MIN_STABLE_MS` (1.2 s) cannot be left toward
lower-precedence evidence; higher precedence (attention) and the
lifecycle transitions (working→completed via artifact evidence,
completed→working via a confirmed new turn) bypass the hold. Damped
evidence re-applies on the next observation after the hold window — in
production the content script's 12 s keepalive guarantees that
re-application path. Flap sequences (`working→idle→working→idle` inside
the window) collapse into the held state, which pins A3's "< 1 spurious
transition per 100 turns" for burst traffic.

## Sources and TTLs (T1)

| Source | Evidence | TTL | Trust |
|---|---|---|---|
| `dom` | engine tick candidates | 30 s | confirmed |
| `network` | request start/end | 15 s | recorded, never downgrades (A2) |
| `title` | title extraction | 60 s | confirmed |
| `visibility` | focus/hidden | 30 s | evidence only |
| `reported` | `sync_tabs` claims | 180 s | confirmed (daemon side) |
| `artifact` | ZIP/turn completion | 600 s | completion evidence |

## The two implementations and the daemon composition (T2)

The TypeScript machine runs in the background worker: one machine per
tab (`statusMachines`), fed by engine ticks (`dom` + `visibility`),
webRequest bookkeeping (`network`), ZIP detection (`artifact`) and HTTP
errors (`needs_attention`, kind mapped from the status code). The
machine's v1 projection is what the tab cache, the `sync_tabs` payload
and the MV3 session snapshot carry; a snapshot restored across a worker
restart seeds the tab's machine with one `reported` observation (the
H-050 contract: no dashboard dip).

The Rust machine runs in the daemon as the **revalidation** half: every
`sync_tabs` claim is fed to the per-tab machine (stored inside the
bounded M13 session cache), and the daemon stores and decides on the
machine's view. One composition rule sits between the machine and the
alert policy: a turn the second guard already confirmed (the working
window lasted ≥ the anti-glitch window) that now reports a lower status
is a genuine turn end — the machine's hold window must not swallow it
(the INV-14 alert path). The anti-glitch itself stays the **second**
guard, configurable per platform via
`notifications.min_working_ms_per_platform` (fallback: the global
`notifications.min_working_ms`).

## Replay and tuning (T4)

- Rust replay: `cargo test -p braid-model --test status_machine_vectors`
  and the demo `cargo run -p braid-model --example status_machine_demo`.
- TypeScript replay: `pnpm --filter @context-braid/extension test:unit`
  (`tests/unit/status_machine.test.ts`).
- The vector file is the single source of truth: a spec change regenerates
  it (`scripts/gen_status_vectors.py` was used to author the initial
  corpus; edit vectors by hand afterwards) and both implementations must
  stay green, or the twins have diverged.

Tuning knobs, in the order they were needed when replaying recorded
traces: the focus window (T3's N) is per-machine configuration; every
other constant is a spec constant in both implementations (they must
never drift — the vectors fail loudly if they do).
