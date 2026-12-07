# Agent Status Protocol (ASP) v1

> **Status:** stable · **Method:** `asp.report` (protocol v2, `docs/protocol/v2.md` §5) · **Schema:** [`schema/asp.v1.json`](../schema/asp.v1.json) · **Milestone:** [M54](milestones/M54.md) · **Track:** `PROTO`
>
> Regenerate the schema with `cargo run -p xtask -- codegen` (drift-checked in CI, M6 A1). The Rust types in `crates/braid-proto/src/v2.rs` are the single source of truth.

## 1. Purpose

Process heuristics (M53) can see *that* a CLI agent runs, but never *what state it is in* — waiting for approval, finished, idle. ASP is the tiny, stable contract that lets any local tool tell ContextBraid the truth directly: **one command, one line of JSON, one socket call**. The M55 Claude Code integration and the M56 CLI-agent wave are its first consumers (M54 A3).

Design rules pinned by M54:

- **Local-only.** Reports travel the daemon's private Unix socket; peer-credential auth (M9 T2) verifies the caller's uid. No network, no telemetry (INV-08).
- **Bounded.** Every payload is size-bounded, sessions expire, reporters are rate-limited (INV-10, INV-13).
- **One truth.** ASP states flow through the same status machine, notification policy and dashboard as browser tabs — no parallel policy (INV-14, INV-15).

## 2. Transport and authorization

`asp.report` is a protocol v2 method on the daemon socket (`daemon.socket_path`): newline-delimited JSON envelopes (`docs/protocol/v2.md` §3), `session.open` first (REQ-014).

- **Peer uid:** every connection is peer-audited at admission (M9 T2); the ASP rate budgets key on the verified uid. Foreign or unverifiable peers never reach the method (`E2001` before any byte).
- **Roles:** the capability `Report` (M9 T3 matrix) is held by `cli` and `app` only. `extension`, `raycast` and `plugin` are denied with `E2003` — cockpit roles read agent state, they never fabricate it.
- **Rate limit:** per-uid token bucket — burst 30, refill 10/s (§6). A runaway reporter is refused with `E4005`; the daemon keeps serving everything else (A2).

## 3. Payload

```json
{
  "v": 2,
  "id": "asp-1",
  "kind": "request",
  "method": "asp.report",
  "params": {
    "state": "needs_attention",
    "agent": "claude-code",
    "session_id": "9f2c-…",
    "repo": "/Users/me/Repos/context-braid",
    "cwd": "/Users/me/Repos/context-braid/crates",
    "title": "refactor the auth module",
    "progress": { "done": 3, "total": 9, "label": "tests" },
    "url": "https://github.com/elcoosp/context-braid/pull/12"
  }
}
```

Result:

```json
{
  "v": 2,
  "id": "asp-1",
  "kind": "response",
  "result": { "session_id": "9f2c-…", "accepted": true, "expires_in_ms": 60000 }
}
```

| Field | Type | Required | Notes |
|---|---|---|---|
| `state` | `working \| needs_attention \| completed \| idle` | yes | the four-state grammar (§4) |
| `agent` | string ≤ 64 | yes | reporter identity, e.g. `claude-code`; becomes the cockpit tab's browser label |
| `session_id` | string ≤ 64 | yes | stable id the reporter owns; repeats refresh one session, no control characters |
| `repo` | string ≤ 4 096 | no | absolute repository path hint; must exist when given (`E3004`) |
| `cwd` | string ≤ 4 096 | no | working-directory hint, resolved through the nearest git root (M53 resolver) |
| `title` | string ≤ 200 | no | human title; defaults to `<agent> — <state>`; shown in cockpit and notifications |
| `progress` | `{done, total, label?}` | no | `done ≤ total`, `total ≤ 10 000`, `label ≤ 120` |
| `url` | string ≤ 2 048 | no | what the session works on; else the resolved repo as `file://…` |
| `branch` | string ≤ 200 | no | M58 T2: the git branch the workspace has checked out; sticky per session like `repo`/`url`, rides the cockpit tab (`branch`) |
| `focused` | boolean | no | M58 T2: whether the reporter's editor window is focused; rides the cockpit tab (`is_focused`); absent ⇒ unfocused, never a guess |

Errors (M29 registry): bounds and path violations → `E3004` (params invalid, title/remedy attached); over-budget reports → `E4005` (rate limited); wrong role → `E2003`; missing handshake → `E2002`.

## 4. State semantics

The four ASP states are the cockpit's own status grammar — a report maps one-to-one onto the dashboard's `AgentStatus`, so the session appears under its repository and notifies exactly like a browser tab (M54 A1, INV-14 dedup applies).

- **`working`** — the agent is executing. The first report opens the cockpit tab; a stable tab id is derived from `session_id` (deterministic across daemon restarts).
- **`needs_attention`** — the agent needs the user (permission prompt, question). Notifies immediately; the user's mute windows apply like for any tab.
- **`completed`** — the agent finished its turn. Notifies once per turn (the turn-scoped policy collapses `completed` and `idle` alerts, INV-14).
- **`idle`** — the agent waits for input; visible, calm, no notification.

**Machine hysteresis applies** (`docs/state-machine.md`): ASP reports enter the M38 status machine as `Reported` evidence. Practical consequences for reporters:

- Dwell ≥ 1.2 s per state — real sessions do anyway; same-instant flapping is damped.
- Attention clears through `working`/`idle` evidence after the hold window; completion evidence never displaces `needs_attention` (a completed report right after an attention prompt is recorded as resolved-by-resumption, not silently dropped).
- **Location is sticky per session:** a report that omits `repo`/`cwd`/`url` keeps the session's last known location, so intermittent reporters never fall out of the cockpit grouping.
- **The branch hint is sticky too (M58 T2):** a report that omits `branch` keeps the workspace's last known branch.

**Expiry (T3):** a session expires when no report arrives within 60 s (`expires_in_ms` in the result is the window). Its cockpit tab is closed; a later report with the same id starts a fresh session.

## 5. Limits (registry summary)

| Limit | Value | Refusal |
|---|---|---|
| Session TTL (heartbeat window) | 60 000 ms | tab closed on expiry |
| Sessions tracked | 256 (least-recently-seen evicted) | INV-13 |
| Report burst per uid | 30 | `E4005` |
| Steady refill per uid | 10 reports/s | `E4005` |
| Reporters tracked | 64 uid buckets (stalest evicted) | INV-13 |
| Field bounds | see §3 | `E3004` |

## 6. Examples — a five-line script (M54 A1)

The helpers below are the published reference implementations (`examples/asp/`); each is a **no-op when the daemon is absent**, so scripts and hooks never break outside a running cockpit.

```bash
# examples/asp/asp-report.sh — drive one session through all states
./examples/asp/asp-report.sh working      claude-code demo-1 "$PWD" "refactoring auth"
./examples/asp/asp-report.sh idle         claude-code demo-1
./examples/asp/asp-report.sh working      claude-code demo-1
./examples/asp/asp-report.sh needs_attention claude-code demo-1 "" "needs permission to run tests"
./examples/asp/asp-report.sh completed    claude-code demo-1
```

Or the raw CLI, one report per line (state held ≥ 1.2 s, §4):

```bash
braid agent report --state working --agent claude-code --session demo-1 --repo "$PWD"
```

Python and Node equivalents ship as `examples/asp/asp-report.py` and `examples/asp/asp-report.js` (standard library only, no dependencies). The Rust walkthrough is `cargo run -p braid-cli --example asp_report_demo`.

## 7. Conformance kit

The conformance suite is `crates/braid-daemon/tests/asp_conformance.rs`; the unit machines live in `crates/braid-daemon/src/asp.rs`. Plan-fidelity:

| Criterion | Test |
|---|---|
| **A1** five-line script, cockpit + notifications | `asp_report_drives_session_through_all_states_and_surfaces_everywhere` |
| **A2** rate limiting protects the daemon | `runaway_reporter_is_rate_limited_and_the_daemon_stays_responsive` + `benches/asp_criterion.rs` |
| **A3** versioned spec, consumed by M55/M56 | this document + `schema/asp.v1.json` + the `asp.v1` feature flag in `session.open` capabilities |
| **T3** peer-uid auth + TTL expiry | `extension_role_is_denied_reporting`, `asp_session_expires_when_heartbeats_stop` |

## 8. Security considerations

- **Who may report:** same-uid processes only (kernel-verified, M9 T2); scripts and agents already run as the user, so ASP grants them nothing new.
- **What is stored:** the payload fields only (§3) — state, agent id, session id, optional title/location/progress. No command lines, no environment, no output content (the M53 A2 privacy posture carries over).
- **Where it goes:** in-memory daemon state and the cockpit surfaces; nothing leaves the machine (INV-08). Session records vanish at TTL expiry.
- **Abuse bound:** the per-uid budget (§5) caps the work one misbehaving reporter can force on the daemon; refusals are coded and actionable (`E4005`).
- **Hooks run arbitrary commands (M55 T4):** installing the Claude Code integration (`braid integrate claude-code`) writes hook entries whose command is the **absolute, pinned path of the installed `braid` binary** (Developer ID–signed per M21). `braid` never executes hook input; it parses the hook JSON, maps it to an ASP report (§3) and exits 0. Uninstall (`braid integrate claude-code uninstall`) restores the user's original settings byte-for-byte from the backup taken at install time.

## 9. Versioning

This document pins **ASP v1**. The wire surface is the `asp.report` method and the `AspReportParams` schema (`schema/asp.v1.json`, version field `v1`); the negotiated capabilities list the `asp.v1` feature. Additive, optional params may join v1; breaking changes require a new ASP version and a new method name (REQ-046's no-reuse rule, applied to protocols).
