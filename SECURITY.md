# Security policy

## Reporting a vulnerability

Please **do not** open a public issue for a security problem.

Report it through GitHub's private vulnerability reporting: open the
repository's **Security** tab and choose **Report a vulnerability**. If that
channel is unavailable, open a blank issue containing only the words
"security report" and nothing else — a maintainer will convert it to a
private advisory.

A useful report names the component (daemon, native messaging host,
extension, app, updater, artifact pipeline, relay), the trust boundary it
crosses (see the [threat model](docs/security/threat-model.md)), a
reproduction or proof of concept, the version and OS you tested, and
whether the issue is already public.

ContextBraid is local-first: the daemon listens on a private run
directory and the optional relay binds loopback unless you change it
([`docs/drop-relay.md`](docs/drop-relay.md)). Reports that assume a
hostile same-user account on an unlocked machine describe an accepted
risk, not a vulnerability — the threat model records those per boundary.

## Response and severity SLAs

Every report is triaged against the [security findings register](docs/security/findings.toml).
Triage assigns one of four severities and starts the remediation clock:

| Severity | Examples | Fix window |
|---|---|---|
| **Critical** | Remote or cross-user code execution, arbitrary file write outside a managed worktree, signing-key or token disclosure | **72 hours** to a fix or a mitigation |
| **High** | Same-user sandbox or capability escape, unauthorized egress of session data, updater downgrade | **14 days** to a fix or a mitigation |
| **Medium** | Bounded information disclosure, a missing guard with a workaround | a dated remediation plan |
| **Low** | Hardening gaps, defense-in-depth | tracked, no window |

A finding is **closed** only by a fix that ships with a regression test.
A mitigation (a documented control that bounds the exposure) or a dated
plan with an owning milestone keeps a medium or low finding open without
breaching this policy; it never closes a critical or high one. Fixes that
land past their window are recorded as breaches in the register rather
than silently closed, so the history stays honest.

The gate `cargo run -p xtask -- security-findings --check` runs in CI on
every pull request: it fails when a critical or high finding is unresolved,
when a medium lacks a mitigation or a live plan, or when a fix overran its
SLA.

## Public summary

Fixed, mitigated and accepted findings are summarized in the
[audit summary](docs/security/audit-summary.md). Unresolved critical and
high findings are not published by identifier until a fix is available;
reports are credited in the summary unless the reporter asks otherwise.

## Supported versions

Security fixes ship on the latest release train. The train in service is
the one named in [CHANGELOG.md](CHANGELOG.md); older lines are not
maintained separately until an LTS branch exists (the long-term support
policy is roadmap milestone M216).
