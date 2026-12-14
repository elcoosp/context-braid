# Artifact pipeline security review (M158)

> Roadmap: `docs/milestones/M158.md` — *Artifact pipeline security review*
> (`SEC`, `M`), Phase E — Artifacts & Flow (`ROADMAP.md` §7, M158).
>
> This document is the M158 **A2** deliverable: the STRIDE analysis of the
> full artifact pipeline with the guard map and the residual risks. The
> **A1** deliverable is the abuse-case suite itself
> (`crates/braid-git/tests/apply_guard.rs`, `crates/braid-store/tests/inspection.rs`,
> `crates/braid-git/tests/apply.rs`).

The pipeline moves untrusted agent output into the user's repositories and
runs the review loop against them (INV-11, INV-12 in `ROADMAP.md` §12); a
flaw has high blast radius. Every stage below names its guards and where
their tests live. "Blocked" always means *fail closed*: the operation
refuses before any filesystem or network effect.

## Stage model and STRIDE analysis

The pipeline stages: **capture** (extension/CLI artifact pickup) →
**ingest** (CAS + store record) → **inspect** (M134 safety analysis) →
**apply** (M140/M141 worktree materialization) → **test** (M142 review
loop) → **push** (M143 publish). The STRIDE classes map per stage:

| Stage | Threat (STRIDE) | Guard | Enforcement point |
| --- | --- | --- | --- |
| capture | Spoofing of the capture origin | capture names/paths are data (`normalize_entry_path` refusal shapes, M140 T4) | `crates/braid-git/src/apply.rs` |
| ingest | Tampering / repudiation of the blob identity | SHA-256 content addressing; hash-deduped atomic ingest; `artifact.*` events | `crates/braid-store/src/cas.rs`, `artifacts.rs` (M131) |
| inspect | DoS via zip bombs, hostile entry counts | bounded central-directory parse: entry/total/per-file caps, ratio cap | `crates/braid-store/src/inspection.rs` (M134) |
| inspect | Information disclosure via symlink/device escapes | zip-slip, absolute, symlink-escape, device, case-duplicate, encrypted detection — `block` fails the gate | `inspection.rs`; `tests/inspection.rs` |
| apply | Elevation via `.git` metadata writes | `.git` component refusal (case-insensitive) | `apply.rs::normalize_entry_path` |
| apply | Elevation via CI config / hooks / shell rc (M158 T2) | `GuardClass::PipelineCritical` — blocked unless `confirm_pipeline_critical` | `crates/braid-git/src/apply_guard.rs`; `tests/apply_guard.rs` |
| apply | Credential overwrite (M141 T3) | `GuardClass::Credential` — blocked unless `confirm_sensitive` | `apply_guard.rs`; `tests/apply.rs` |
| apply | Filename spoofing / prompt injection (M158 T1) | invisible/bidi-reordering character refusal; the review-visible name cannot diverge from the on-disk name | `apply_guard.rs::refuse_invisible_characters`; `tests/apply_guard.rs` |
| apply | Privilege persistence via file modes (M158 T2) | `restrict_file_mode` clamps every write target to `mode & 0o755` (no setuid/setgid/sticky, no group/world write) | `apply_guard.rs`; `tests/apply_guard.rs` |
| apply | Escalation via execution | nothing from the artifact is ever executed; the pipeline only writes bytes and shells out to `git` itself (M140 T4) | `apply.rs` |
| test | Elevation via the review loop | commands come from the repo's own config files, run under the scrubbed-env tier with per-step deadlines and bounded logs (M142) | `crates/braid-git/src/review.rs` |
| push | Repudiation / irreversibility | protected branches demand `--confirm-protected`; the provenance ledger records every operation (M143/M144, INV-12) | `crates/braid-git/src/publish.rs`, `undo.rs` |
| all | Denial of service | bounds everywhere: entry counts, byte totals, branch-segment caps, git-invocation timeouts (INV-13) | per-module constants |

## M158 additions (this review)

The review found one guard class missing and two hardening gaps; all three
landed with this milestone:

1. **Pipeline-critical path class** — the M141 credential list did not
   cover CI/CD config (`.github/workflows/*`, `.gitlab-ci.yml`,
   `.circleci/*`, `Jenkinsfile`, `.drone.yml`, `.travis.yml`,
   `azure-pipelines.yml`), custom hooks dirs (`.githooks/*`) or the shell
   rc files (`.zshrc`, `.zshenv`, `.zprofile`, `.bashrc`, `.bash_profile`,
   `.profile`, `.fishrc`, `.config/fish/*`). A malicious artifact could
   have rewritten CI config or a shell rc inside the applied worktree —
   and the review loop *executes* commands from that worktree. Now
   blocked by default with an explicit, separate override
   (`confirm_pipeline_critical`), so an artifact may confirm one class
   and not the other.
2. **File-mode restriction** — a write target that already existed keeps
   its mode across the pipeline's `fs::write`; an over-permissive
   leftover (setuid, world-writable) could survive an apply. Every write
   is now clamped to `mode & 0o755`.
3. **Unicode path normalization** — the guard comparisons were
   ASCII-case-only, and a filename carrying bidi-override/zero-width/
   control characters could render as something it is not (the
   prompt-injection vector the T1 abuse list names). The sensitive match
   now folds case over full Unicode, and the invisible/bidi class is
   refused outright.

## Abuse-case suite (A1)

- `crates/braid-git/tests/apply_guard.rs` — CI config blocked by default
  and applied with the override (archive and patch flows); the
  pipeline-critical shape list; invisible/bidi filename refusals; mode
  clamping end-to-end and unit-level.
- `crates/braid-git/tests/apply.rs` — hostile path shapes (`.git/hooks`
  among them), the credential override, the secret gate.
- `crates/braid-git/tests/patch_apply.rs` — sensitive patch paths
  refused unless confirmed; secret-bearing patches blocked.
- `crates/braid-store/tests/inspection.rs` — zip-slip, symlink escapes,
  device files, case duplicates, zip-bomb ratio/total, encrypted entries.

## Residual risks (with owners)

| Risk | Severity | Mitigation status | Owner |
| --- | --- | --- | --- |
| The guard lists are deny-lists: a *new* pipeline-critical shape (a new CI vendor path) is applied until the list learns it | Medium | Documented extension point in `apply_guard.rs`; the conformance suite pins the current list so drift is visible | Pipeline maintainers (M158 follow-ups ride the E phase) |
| NFC/NFD filename collisions are not folded (would need a Unicode normalization crate); two visually identical names can still be distinct on disk | Low | Both names still normalize through the same refuse/fold rules; the abuse cases that matter (spoofing, escape, guard bypass) are refused | Pipeline maintainers |
| The review loop executes repo-configured commands; a poisoned `.braid-review.toml` inside the artifact's tree is honored (M142 design) | Medium | The scrubbed-env tier, deadlines and bounded logs cap the blast radius; the M158 pipeline-critical class now blocks *writing* CI config, but repo-local review configs remain in scope by design | M142 owners; revisit at M160 gate |
| The mode clamp is Unix-only (`chmod` semantics); on non-Unix targets it is a documented no-op | Low | The pipeline targets macOS/Linux; the clamp is cfg-gated and the acceptance check runs on Unix CI | Pipeline maintainers |

## Verification

- `cargo test -p braid-git --test apply_guard` — the M158 suite, green.
- `cargo test --workspace --all-features` — no regression across the
  pipeline crates.
- `cargo clippy --workspace --all-targets --all-features -- -D warnings -W pedantic`
  — zero warnings (the M0 gate command).
