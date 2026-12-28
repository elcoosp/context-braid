# Security audit summary

> **Milestone:** [M162](../milestones/M162.md) · **Track:** `SEC` · **Scope:** T3 — "Publish an audit summary and responsible-disclosure policy updates."

## Status of the assessment

The **external** security assessment (M162 T1) has **not run yet**. This
summary reports the state of the internal reviews that precede it, so the
public record is honest about what has and has not been examined:

| Leg | State | Evidence |
|---|---|---|
| Threat model across the trust boundaries (M161 T1) | done | [threat-model.md](threat-model.md) — seam inventory pinned by the audit-package gate |
| Internal pre-audit pass: entitlement review, findings closure join, analyzer matrix (M161 T3) | done | [audit-prep.md](audit-prep.md); geiger/Semgrep/CodeQL run nightly in CI |
| Artifact-pipeline security review (M158) | done | [artifact-pipeline-review.md](artifact-pipeline-review.md) |
| Privacy and data-inventory disclosure audit (M163) | done | [PRIVACY.md](../../PRIVACY.md), the egress-audit gate |
| External assessment by an independent firm or reviewers (M162 T1) | **not started** | — |

When the external assessment reports, its findings join the
[register](findings.toml) and this summary is updated from the gate's
output, not by hand.

## How findings are tracked

Every finding lives in [docs/security/findings.toml](findings.toml) with a
severity, a disposition and the dates that drive the remediation windows
in [SECURITY.md](../../SECURITY.md) (critical 72 hours, high 14 days). The
gate `cargo run -p xtask -- security-findings --check` runs on every pull
request and fails when a critical or high finding is unresolved, when a
medium has neither a mitigation nor a live dated plan, or when a fix
overran its window.

## Findings with a public disposition

Unresolved critical and high findings are not listed here by identifier
until a fix ships.

| ID | Severity | Disposition | Summary |
|---|---|---|---|
| SEC-001 | medium | **fixed** 2026-12-27 | The App Group entitlement was justified only in plist comments; `entitlements.md` now carries the justification and the entitlement review fails closed on an undocumented key (`xtask/src/audit_package_tests.rs`). |
| SEC-002 | medium | accepted (owner M10) | Frame flood from a same-UID local process; frame and connection caps bound amplification. A same-UID process can always spend its own machine's resources. |
| SEC-003 | medium | accepted (owner M18) | A same-UID attacker can rewrite the launchd plist; the agent runs from the signed, notarized install location and the doctor flags permissive layouts. |
| SEC-004 | medium | accepted (owner M138) | Relay abuse on a hostile LAN: loopback bind by default, signed one-time upload grants, opt-in; TLS-on-LAN is a documented deployment choice. |
| SEC-005 | medium | mitigated (owner M158) | Prompt injection: untrusted content is parsed and rendered, never executed; the residual risk against the human is documented in the store copy. |
| SEC-006 | low | accepted (owner M36) | Private-API probing is opt-in and off by default; the entitlement set stays minimal. |

No critical or high finding is open. No fix has overrun its window.

## Reporting

See [SECURITY.md](../../SECURITY.md) for the private reporting channel and
the response SLAs.
