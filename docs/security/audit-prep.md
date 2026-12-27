# Audit preparation — internal pre-audit pass (M161)

> **Milestone:** [M161](../milestones/M161.md) · **Track:** `SEC` · **Scope:** T2 — "Assemble audit package: architecture docs, build instructions, SBOMs, previous findings (M0 table) with closure evidence, fuzz corpora, test accounts." and T3 — "Internal pre-audit pass: run static analyzers (Semgrep, `cargo geiger`, CodeQL), dependency review, and entitlement review."

This is the pre-audit report external reviewers (M162) receive together with the [threat model](threat-model.md). Everything in it is machine-checkable: `cargo run -p xtask -- audit-package --check` rebuilds the whole package from the tree, joins the findings closure, reviews the entitlements and fails closed on any gap.

## The audit package

`cargo run -p xtask -- audit-package --out <dir>` assembles:

| Artifact | Source |
|---|---|
| `README.md` | the package guide + the clean-checkout verification commands (A2) |
| `threat-model.md`, `audit-prep.md` | copied verbatim from `docs/security/` |
| `inputs/` | PRIVACY.md, the entitlements/dependency-policy/artifact-pipeline reviews, the M32 re-audit, the M0 catalogue, the usability findings ledger, the protocol v2 spec, AGENTS.md, `Cargo.lock` |
| `inputs/plists/` | the three committed `.entitlements` files the review parses |
| `findings-closure.csv` | the join of the M0 catalogue (71 findings) with the M32 re-audit verdicts — a finding without a verdict fails the build |
| `entitlement-review.csv` | per-plist keys → documented justification |
| `sbom-manifest.md` | the release SBOM legs + the local regeneration commands + the `Cargo.lock` SHA-256 |
| `fuzzing-manifest.md` | the libFuzzer target list from `fuzz/fuzz_targets/`, seeds and the corpus convention |
| `test-accounts.md` | the fixture/fake provisioning note (local-first: no accounts exist to provision) |
| `report.json` | the machine-readable summary (counts, analyzer matrix, lock digest) |

A2 ("audit package builds from a clean checkout following its README") is enforced by `verify_package` + the acceptance tests (`xtask/src/audit_package_tests.rs`); the CI `rust` job runs the gate as `cargo run -p xtask -- audit-package --check`.

## Entitlement review (T3, ran)

The review parses every committed plist with XML comments stripped, so prose inside a comment can never pass as an entitlement key:

| Plist | Keys | Documented |
|---|---|---|
| `apps/ContextBraid/ContextBraid/entitlements` (bundle `ContextBraid.entitlements`) | `com.apple.security.application-groups` → `group.com.contextbraid` | yes — [entitlements.md](entitlements.md) §App Group |
| `safari-app/ContextBraid/ContextBraid.entitlements` | `com.apple.security.application-groups` → `group.com.contextbraid` | yes — same section |
| `safari-app/ContextBraidExtension/ContextBraidExtension.entitlements` | `com.apple.security.application-groups` → `group.com.contextbraid` | yes — same section |

The release CLI/host pair stays the **empty** entitlement set, byte-pinned by `crates/braid-cli/tests/release_signing.rs` (`braid_cli::installer::signing::entitlements_plist`). The review found the App Group rows undocumented in [entitlements.md](entitlements.md) (they were justified only in the plists' own comments and the M48/M118 milestone files); this delivery adds the section — the review's first finding, fixed.

## Findings closure evidence (T2, ran)

The package's `findings-closure.csv` joins all 71 M0 catalogue rows to their M32 re-audit verdicts. At this tree the re-audit's owned-open rows belong to milestone deliveries that landed after the gate was recorded (their status lines were reconciled by the later rows' delivery trains); the gate bar this package re-reports is **S1/S2 owned-open = 0**. The live M129 usability ledger (`docs/usability/findings.toml`: 16 fixed + U-005 scheduled to M130's human leg) is copied under `inputs/usability-findings.toml`.

## Analyzer matrix (T3)

| Leg | Status | Where / command |
|---|---|---|
| Entitlement review | **ran** (this delivery) | `cargo run -p xtask -- audit-package --check` |
| Findings closure join | **ran** (this delivery) | same gate |
| Dependency review | CI-owned | `supply-chain` job: `cargo deny check advisories bans licenses sources`, `cargo audit`, the pnpm audit gate with the expiry-dated allow-list, gitleaks (M4) |
| cargo geiger (unsafe density) | CI-owned | nightly `audit-prep` job (added by this delivery): `cargo install --locked cargo-geiger && cargo geiger --workspace --all-targets` |
| Semgrep | CI-owned | nightly `audit-prep` job: `semgrep scan --config p/default --metrics=off` |
| CodeQL | CI-owned | nightly `audit-prep` job: `github/codeql-action` over `javascript-typescript` |
| CycloneDX SBOMs | CI-owned | release workflow (M4 T3): `cargo cyclonedx --all --format json` + pnpm's native emitter; local commands recorded in the package's `sbom-manifest.md` |

**Not-run locally, with reasons:** cargo-deny/cargo-audit/geiger/semgrep/CodeQL are not installed in the delivery sandbox and the heavy installs were not reproducible for every reviewer; the commands are recorded verbatim above and wired into CI so the legs run on every nightly instead of once here. The two legs that could run locally (the entitlement review and the closure join) ran green. This is the M32/M130/M160 gate convention: the runnable subset runs, the CI-owned legs are recorded with their owners.

## Baseline repairs and micro-debt (this delivery)

- The App Group entitlement justification moved from plist comments into [entitlements.md](entitlements.md) — the review's finding (see above).
- No `#[allow]`/`#[expect]` suppression was added or removed (the tree audits clean: the suppression grep is empty at HEAD).
- Pre-existing micro-debt noted for owners, unchanged: `crates/braid-core` remains the documented deprecated re-export shim (its retirement is a release-coordination act, not a drive-by); the M159 review-queue wire files ride the grandfathered line-budget exception (`crates/braid-model/tests/source_file_budget.rs`, owner recorded there).
