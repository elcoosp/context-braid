# Drop compatibility suite (M157)

The versioned sandbox-capability matrix that drives Drop prompt method
selection (T3), the probe prompt that captures a sandbox's profile (T1), and
the regression reporter that opens an issue when a capability drops between
matrix versions (A2).

## The matrix

The matrix is a plain JSON document — `version` plus one row per supported
platform recording the tools it offers and the egress it has. The shipped
default lives in `crates/braid-daemon/src/drop_compat.rs` as a versioned
constant; `matrix.json` here is the community-maintained file (the same shape,
extended with real sandboxes as maintainers record them).

```json
{
  "version": 1,
  "platforms": [
    {
      "platform": "codex-cli",
      "https_egress": true,
      "can_reach_github": true,
      "can_reach_arbitrary_https": true,
      "has_shell": true,
      "has_python": true
    }
  ]
}
```

Each row:

| field                       | meaning                                                    |
|-----------------------------|------------------------------------------------------------|
| `platform`                  | The platform id (`codex-cli`, `claude-code-web`, …).       |
| `https_egress`              | Whether any HTTPS egress exists.                           |
| `can_reach_github`          | Whether `api.github.com` is reachable (GitHub transports). |
| `can_reach_arbitrary_https` | Whether arbitrary HTTPS is reachable (relay, S3).          |
| `has_shell`                 | Whether a shell is available (the shell template).         |
| `has_python`                | Whether only Python is available (the python template).    |

## Method selection (T3)

`braid_daemon::drop_compat::select_capability(matrix, settings, platform)` is
the seam `drop_prompt::render_prompt` consults. It picks the best capability
the platform can execute **and** the configured transport can reach:

- `Shell` when the platform has a shell and the transport is reachable.
- `Python` when the platform has Python (and no shell) and the transport is
  reachable.
- `NoNetwork` otherwise — including when the configured transport is
  unreachable from the sandbox (the upload cannot land; the deliverable goes
  to the watched folder). This is the honest degraded state (INV-15), never a
  silent guess.

The `MatrixMethodSelector` returns the full `MethodChoice` (capability +
transport kind + rationale) for the UI/diagnostics.

## The probe prompt (T1)

`capability_probe_prompt()` ships a shell snippet the user runs inside an
agent sandbox to capture its profile. The printed lines map directly onto a
matrix row; the user pastes the result into `matrix.json`. The probe captures
**only** the sandbox's capability fingerprint — no user data, no conversation
content.

## Regression reporting (A2)

`detect_regressions(previous, current)` diffs two matrix versions and returns
one `CapabilityRegression` per platform that lost a capability or a
transport. A `RegressionReporter` then acts:

- `RecordingReporter` — captures regressions in memory (tests).
- `GithubIssueReporter` — opens a GitHub issue on the configured drop repo
  over the existing `DropHttp` seam (no new network destination — INV-08),
  titled with the platform and the version transition, labelled
  `drop-compat`/`regression`.

The nightly canary (`.github/workflows/drop-compat-canary.yml`) runs the
contract suite unconditionally and the live probe (against test accounts
permitted by each agent's terms) when a maintainer opts in via
`DROP_COMPAT_PROBE_ACCOUNTS`.

## See also

- `crates/braid-daemon/src/drop_compat.rs` — the implementation.
- `crates/braid-daemon/tests/drop_compat.rs` — the contract tests pinning A1/A2/T3.
- `matrix.json` — the community-maintained matrix file.
- `docs/milestones/M157.md` — the milestone plan and acceptance criteria.
