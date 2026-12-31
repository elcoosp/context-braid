# Artifacts & Flow gate (M160) — gate checklist

M160 T1/A1 (`docs/milestones/M160.md`): "Full e2e scenarios: browser ZIP →
inbox → apply → tests → PR; patch from response; CLI agent turn; fan-out
compare; sandbox escape tests; 72 h soak" and "Gate checklist green; budgets
met; no S1/S2 open." This document is the A1 artifact, in the
`docs/gate/m130-checklist.md` convention: every row carries its real seam,
its result and its owner. Executed on the delivery tree on top of `main` @
`41276e39` (M159 slice 2), with the workspace staged at `0.95.0-beta.1` (the
T2 train, below).

**Delivery-session status (final).** Every machine-runnable leg below ran
green on the final delivery tree; the legs the sandbox cannot run are
exactly the recorded CI/macOS/human rows. Two gate defects were found and
fixed by this delivery (drift register rows 5–6): the M159 train's
un-regenerated schema markers and README version citations (codegen
`--check` and `docs-lint` red at HEAD before this session), and the M28
soak rig's epoch-clock baseline (the warm-up window was dead code, so the
5-minute smoke read its own startup allocator ramp as a 23.8–93.6 %/h RSS
leak; the external `/proc` curve over the same run was flat at +0.18 %).
No row below is claimed green that was not observed green.

## T1 — the e2e scenario legs

Every scenario the task names is automated through a real seam and ran
green on this tree (`/tmp/gates/*.log` in the delivery session; the exact
per-suite counts are in `.github/pr-body.md`).

| # | Scenario (M160 T1) | Real seam / suite | Result |
|---|---|---|---|
| 1 | Browser ZIP → inbox → apply → tests → PR | `crates/braid-daemon/tests/download_manager.rs` (stream → `.part` → M134 inspection → atomic rename → delete-remote, INV-06) → `crates/braid-cli/tests/artifacts_apply.rs` (the isolated-worktree apply pipeline, M140) → `crates/braid-cli/tests/artifacts_review.rs` + `crates/braid-git/tests/review_loop.rs` (the build→lint→test loop under the scrubbed-env tier, M142) → `crates/braid-git/tests/artifact_publish.rs` (the amend→push→PR write seam with the protected-branch guard, M143) | green (daemon leg + cli leg) |
| 2 | Patch from response | `crates/braid-git/tests/patch_apply.rs`, `crates/braid-git/tests/response_blocks.rs` (M141/M148 parsers), `crates/braid-cli/tests/artifacts_apply_response.rs` (Apply last response end-to-end) | green |
| 3 | CLI agent turn | `crates/braid-daemon/tests/cli_capture.rs` + `crates/braid-git/tests/cli_capture.rs` (M153 capture), `crates/braid-cli/tests/cli_agents_integration.rs` (the ASP/hook reporters through the real binary, M55/M56) | green |
| 4 | Fan-out compare | `crates/braid-daemon/tests/fanout.rs` + `crates/braid-model/tests/fanout.rs` (M151: prompt fan-out, per-tab comparison fold) + `crates/braid-daemon/benches/fanout_criterion.rs` (bench harness green) | green |
| 5 | Sandbox escape tests | `crates/braid-git/tests/sandbox.rs` (the M154 tier model: scrubbed-env default, `sandbox-exec` profile, container runtime detection, fail-closed policy) + `crates/braid-daemon/tests/sandbox.rs` (the daemon-side gating) | green |
| 6 | 72 h soak with the app running | the nightly soak rig + the app | **not-run — CI owns it** (`nightly-soak`, the 24 h wall-clock leg; the app leg is macOS-only). The local 5-minute leg is row 13; the M28 rig defect this session found and fixed is drift-register row 6 |
| 7 | Budgets (daemon) | `cargo run -p xtask -- budgets --check` vs `perf/last-loadtest.json` (frozen M32 baselines) | green — every enforced row within tolerance at `0.95.0-beta.1` |
| 8 | Budgets (native app) | `scripts/measure-app-metrics.sh` writes `perf/last-appmetrics.json` from a standalone app process (skips when load1 > 8), then `cargo run -p xtask -- budgets --check-app` gates it (CI `app-budgets` job, pinned macOS leg; `app_rss_mb` carries an owned exception to 2027-06-30) | **not-run locally under load** — shared host load1 > 8, script skipped; CI owns the gate |
| 9 | Localization review | `node scripts/i18n/check.mjs` (6 surfaces × 14 locales, placeholders + pseudo-locale + Rust key lint), `pnpm run check:sync`, raycast `i18n:check` | green — 14 locales fully translated |
| 10 | TypeScript regression | `pnpm -r typecheck`; extension / raycast / testkit unit suites | green (counts in the PR body) |
| 11 | The xtask gate set | `version-check`, `codegen --check`, `api-diff --check`, `docs-lint`, `error-lint`, `divergent-defaults`, `registry --check`, `ci-pin --check`, `adapter-conformance`, `adapter-health --check` | green at the bumped tree (`0.95.0-beta.1` markers regenerated) |

## T2 — performance/memory with large artifacts + the upgrade leg

| # | Leg | Real seam / suite | Result |
|---|---|---|---|
| 12 | Large artifacts: streaming ingest/inspect/export | `crates/braid-store/tests/streaming.rs` (M155: the streaming hash/inspect path over large blobs) + `crates/braid-store/benches/streaming_criterion.rs` + `handoff_criterion.rs` (bench harness green) + the recorded budget rows `stream_hash_256mb_ms`, `storage_plan_1k_items_ms`, `patch_500_hunks_ms` (`budgets --check`) | green |
| 13 | Soak (local leg) | `cargo run -p xtask -- soak --minutes 5` (the M28 wall-clock rig) | green — **smoke verdict**: 5 min sits inside the 10-minute warm-up window, so the rig reports `WarmupNotReached` honestly and exits 0; the A1 growth verdict belongs to the nightly long form (row 6). The rig's epoch-clock defect is fixed this session (drift-register row 6) |
| 14 | Upgrade tests from v0.9 | `crates/braid-cli/tests/upgrade_from_v0_9.rs` (NEW, this delivery): the golden `fixtures/v0_9_store_schema.sql` extracted verbatim from the v0.9.0-beta.1 tree (`41276e39`, byte-identical to the bump `5e080365`), `sqlite_master`-equality against the real runner, every Phase-E durable family (M131 artifacts + CAS blob, M140 apply mapping, M142 review verdict, M144 ledger, M150 hand-off link, M152 notes/bookmarks) written and read back through the real service seams, reopen clean, and the first-run config template through the real layered loader | green — 3/3 (`v0_9_schema_is_the_current_schema`, `v0_9_store_carries_the_phase_e_families_through_the_real_seams`, `v0_9_config_loads_through_the_real_loader`) |
| 15 | Upgrade tests from v0.5 / v0.2–v0.3 | `crates/braid-cli/tests/upgrade_from_v0_5.rs` (13 → 15, the M130 gate regression), `upgrade_from_v0_2.rs` (the M32 regression) | green |

## T3 — the v0.95 beta train

Staged on this tree, per the M32/M130 gate convention (the tag produces the
release; the publish step is intentionally not-run from this tree):

- The workspace bumped `0.9.0-beta.1` → `0.95.0-beta.1` via
  `node scripts/sync-version.mjs --set` (every manifest, the wxt config,
  the store-listing zip names); `Cargo.lock` refreshed, the schema markers
  regenerated (`cargo run -p xtask -- codegen`, the local-API snapshot via
  `braid local-api --print-openapi`), and the full parity gate set is
  **green at the bumped tree** (row 11).
- Notes + migration + rollback: `docs/releases/v0.95.0-beta.md` — no store
  schema change since v0.9 (15 is `LATEST_VERSION` and the upgrade leg is
  pinned by row 14), so the one manual step remains the pre-upgrade
  `braid.db` snapshot; the E4002 downgrade guard is unchanged.
- **Post-tag, not-run:** the 3-week beta-feedback triage and the S1/S2 fix
  pass are release-driver legs after the tag — nothing in the tree stands
  in for beta users.

## A1 — the gate criteria

- **Checklist green:** rows 1–5, 7, 9–15 green on the final delivery
  tree; rows 6, 8 are the recorded CI/macOS legs — the M32 convention
  ("runnable subset green; CI rows recorded").
- **Budgets met:** row 7 (daemon budgets vs the frozen M32 baselines) and
  the recorded rows (`stream_hash_256mb_ms`, `storage_plan_1k_items_ms`,
  `patch_500_hunks_ms`) hold within tolerance; row 8 is the macOS leg,
  CI-owned, unchanged inputs.
- **No S1/S2 open:** the M129 findings ledger
  (`docs/usability/findings.toml`) stands at 16 fixed + 1 scheduled (U-005,
  S3, the human stopwatch run, owner M130's human leg). The M32 re-audit's
  owned-open rows are all closed by their owners at this tree. The M28 rig
  defect fixed this session was S4-class tooling drift, not a product
  finding (the product's RSS curve was flat). **S1/S2 open: 0.**

## A2 — documented limits and supported-platform matrix

Published with this gate:

- **Drop transports (4):** GitHub release / GitHub repo branch / local or
  iCloud Drive folder / S3-compatible bucket, plus the M138 optional
  self-hosted Drop Relay (`crates/braid-relay` + `crates/braid-drop-relay`,
  conformance-pinned by `drop_transport_conformance.rs`).
- **Real-sandbox compatibility matrix (4 profiles):**
  `docs/drop-compat/matrix.json` (M157: `codex-cli`, `python-only-sandbox`,
  `claude-code-web`, `locked-sandbox`) with the capability rules
  `braid_daemon::drop_compat::select_capability` serves.
- **Agent platforms (17 registry adapters):** `registry/platforms.yaml` —
  12 web chat/coding platforms + the CLI/editor agents — health-checked by
  `adapter-health --check` and conformance-checked by
  `adapter-conformance` (16 adapters with fixtures, M205 pipeline).
- **Browsers:** Chrome/Brave MV3, Firefox MV3 (`140.0+`, MV2 fallback),
  Safari via the M48 container (`safari-app/`, CI-owned build).
- **CLI agents:** the ASP reporters (M54) for Claude Code hooks (M55) and
  Codex CLI / Gemini CLI / aider / goose / opencode (M56), shell
  integration (M184 seam) and editor agents over ACP (M58).
- **Documented limits:** the artifact pipeline's caps are code and
  budget-pinned (`budgets --check`): archive inspection bounds
  (zip-bomb ratio + total caps, M134), CAS quota/retention hooks (M131),
  streaming size budgets (M155), review-loop per-step deadlines and
  bounded ANSI-stripped logs (M142, INV-13), the queue bounds on
  `queue.*` (M159). The remaining platform rows (Windows/Linux) are the
  explicitly conditional M214–M215 spikes — not Phase-E scope.

## Drift register (plan ↔ code, both directions)

Recorded per the delivery protocol; the plan docs are not edited to match
reality except the milestone rows this delivery owns (M160's status +
completion notes, M130's re-run rows — the plan's own §11 hand-off rule).

1. **M129 and M130 stay 🟨.** Their remaining nouns are human legs (the
   M129 moderated sessions / SUS bars / U-005 stopwatch; M130's post-tag
   beta triage and adoption summary) — the instruments are complete and
   the plan's own protocol forbids synthetic scores. Both machine scopes
   are exhausted and documented in their completion notes; this gate
   certifies Phase E, not those rows' human legs.
2. **The ✅-over-⬜ and reverse drift the M130 checklist recorded** (13
   rows over not-started dependencies; M177/M178/M185/M179/M180/M191/M200
   code-present-status-stale) stands unchanged — this gate certifies only
   the Phase-E rows and does not flip rows it does not own.
3. **M159 landed after the M130 gate delivery** (slice 1–2 on top of the
   0.9.0-beta.1 train) and left two gate defects this session repaired:
   the `queue.*` schema markers were never regenerated (codegen `--check`
   red at HEAD — `schema/protocol.v2.json` + the client version marker
   are current again) and the M159 slice-2 review-queue example broke
   `cargo fmt --all -- --check` (reformatted).
4. **README version citations were stale at `v0.5.0-beta.1`** — the M130
   bump session never updated them (docs-lint, the pending re-run row,
   caught it). Cited now, at the shipped train.
5. **The M159 slice-1 notes recorded codegen as not-run (ENOSPC)**; the
   regen ran in this session at the bumped tree — the drift it recorded is
   closed.
6. **The M28 soak rig's warm-up window was dead code** (`xtask` fed epoch
   milliseconds into a run-relative `warmup_ms` comparison, so the
   baseline was always the first sample at t≈0 and startup allocator
   ramp-up read as a leak: 93.6 %/h then 23.8 %/h across two runs while
   the external `/proc` RSS curve stayed flat at +0.18 %). Fixed to the
   documented M28 A1 contract ("growth > 5 %/h **after warm-up**"):
   run-relative sample clock + the honest `WarmupNotReached` smoke
   verdict + the first violation-pinning tests
   (`crates/braid-daemon/src/soak.rs` tests, `xtask/src/soak.rs` clock
   test). The nightly long form now judges growth from the post-warm-up
   baseline as documented; no budget or product code changed.
7. **Toolchain.** The plan pins no toolchain file; CI pins `stable` and the
   workspace carries `edition = "2024"`. This delivery ran rustc 1.101.0
   stable (2026-12-22) — the same channel and point release the M129/M130
   deliveries recorded.
