# ContextBraid docs index

M30 T3: a single entry point for the `docs/` tree so contributors do not have to
`ls` their way to the right spec.

## Roadmap & milestones

- [`../ROADMAP.md`](../ROADMAP.md) — the multi-year plan (phases, lanes,
  invariants §12, risk register §13, status tracking §16).
- [`milestones/`](milestones/) — one self-contained work order per milestone
  (`M0.md` hardening, `M1.md`…`M218.md`). Each carries goal, why, tasks,
  acceptance criteria, verification, risks, and (when shipped) completion notes.
- [`../AGENTS.md`](../AGENTS.md) — architecture, build/deploy commands,
  performance invariants, conventions.
- [`../CONTRIBUTING.md`](../CONTRIBUTING.md) — how to run the gates, pick the
  next milestone, and land a change.

## Specifications

- [`protocol/v2.md`](protocol/v2.md) — the line-delimited JSON IPC protocol v2
  (the `schema/protocol.v2.json` is its schemars projection; `cargo run -p
  xtask -- codegen` regenerates both).
- [`asp.md`](asp.md) — the Agent Status Protocol v1 (tiny open reporting
  protocol, M54).
- [`state-machine.md`](state-machine.md) — the agent status state machine.
- [`terminals.md`](terminals.md) — terminal/multiplexer focus integration.
- [`forge-capabilities.md`](forge-capabilities.md) — forge provider capability
  matrix (M73/M78/M79).
- [`firefox-parity.md`](firefox-parity.md) — Firefox MV3 parity plan (M49).
- [`ux-principles.md`](ux-principles.md) — the five UX principles (calm,
  fast, keyboard-first, honest about state, zero surprise network) every
  front-end is judged against (M89).
- [`shortcuts-gallery.md`](shortcuts-gallery.md) — the `braid://` URL
  grammar and the Shortcuts/Siri App Intents gallery (M99).
- [`accessibility-audit.md`](accessibility-audit.md) — the per-surface
  accessibility audit protocol: the manual VoiceOver/keyboard walk, the
  non-color status vocabulary and the scripted contrast checks (M120).
- [`keyboard.md`](keyboard.md) — the keyboard model: the generated
  shortcut map across app windows, Raycast and the global hotkeys, the
  ⌘/ cheat-sheet overlay and the conflict rules (M127).
- [`reliability.md`](reliability.md) — the reliability SLOs `braid stats`
  exposes, how each is measured, and the auto-repairs `braid doctor --fix`
  applies with its repair log (M165).
- [`ai-integrations.md`](ai-integrations.md) — the AI assistant surfaces:
  the Raycast AI tools (status/focus/pack with confirmations), the tuned
  Siri/Shortcuts App Intents and their privacy filters, and how both
  relate to the M196 MCP server (M200).

## Drop Relay & transports

- [`drop-relay.md`](drop-relay.md) — the self-hosted Drop Relay reference.
- [`drop-relay/`](drop-relay/) — transport specs.
- [`drop-compat/`](drop-compat/) — compatibility canaries.

## Architecture decisions (ADRs)

- [`adr/`](adr/) — Architecture Decision Records (numbered, immutable). Open a
  new ADR for any decision that becomes a long-term constraint.
  - [`adr/0020-native-app-architecture.md`](adr/0020-native-app-architecture.md)
    — the native app is a SwiftUI/AppKit thin client; the daemon stays a
    separate supervised helper; Raycast remains a first-class client (M89,
    scaffolds M90).

## Releases & security

- [`releases/`](releases/) — release notes per version (generated from
  Conventional Commits by `git-cliff`, M31); the beta notes, migration guide
  and rollback live in [`releases/v0.5.0-beta.md`](releases/v0.5.0-beta.md),
  [`releases/v0.9.0-beta.md`](releases/v0.9.0-beta.md)
  and [`releases/v0.95.0-beta.md`](releases/v0.95.0-beta.md).
- [`gate/m32-re-audit.md`](gate/m32-re-audit.md) — the M32 foundation-gate
  re-audit of all 71 M0 findings (every row closed or owned).
- [`gate/m130-checklist.md`](gate/m130-checklist.md) — the M130 native-app
  gate checklist (the T1 legs, the A1 criteria and the drift register).
- [`gate/m160-checklist.md`](gate/m160-checklist.md) — the M160
  artifacts-and-flow gate checklist (the e2e scenario legs, the upgrade
  leg, the published limits/platform matrix and the drift register).
- [`security/`](security/) — threat model, audit notes.
- [`security/findings.toml`](security/findings.toml) — the M162 security
  findings register (SLA triage, A1).
- [`security/audit-summary.md`](security/audit-summary.md) — the public
  audit summary (M162 T3).
- [`../SECURITY.md`](../SECURITY.md) — vulnerability reporting and the
  severity SLAs (M162 A2).
- [`../PRIVACY.md`](../PRIVACY.md) — the data inventory and zero-telemetry
  promise (INV-08).
- [`releasing.md`](releasing.md) — the release train (M31).

## Performance

- [`../perf/budgets.toml`](../perf/budgets.toml) — the performance budgets
  (ROADMAP §6 targets; INV-16, M27/M128), enforced by `xtask budgets`.
- [`../perf/certification.toml`](../perf/certification.toml) — the M164
  reference-machine certification ledger (one `[[run]]` per machine and
  budget row; T1/A1).
- [`performance.md`](performance.md) — the public performance page: every
  budget against its reference-machine measurements, with the methodology
  (M164 A2; rendered from the two files above).

## Operations

- [`man/`](man/) — generated man pages (`cargo run -p xtask -- man-pages`, M19).
- [`../scripts/deploy-local.sh`](../scripts/deploy-local.sh) — local macOS daemon
  deploy (M30 T2).
