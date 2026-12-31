# Contributing to ContextBraid

ContextBraid is a local-first macOS workspace cockpit linking Git repositories,
code editors, and browser AI agents. It is built by AI coding agents under human
review against the multi-year [`ROADMAP.md`](./ROADMAP.md) (219 milestones,
`docs/milestones/M*.md`). This guide is the copy-pasteable entry point a fresh
clone needs so any contributor — human or agent — can run the gates, pick the
next milestone, and land a change without regressing an invariant.

## 1. Repository layout

- `crates/` — the Rust workspace (`braid-model`, `braid-proto`, `braid-platform`,
  `braid-git`, `braid-host`, `braid-daemon`, `braid-store`, `braid-cli`,
  `braid-core`, `braid-relay`, `braid-drop-relay`). `crates/braid-cli` ships the
  `braid` binary; `crates/braid-host` is the native-messaging shim.
- `xtask/` — repo automation gates (`codegen`, `ci-pin`, `error-lint`,
  `divergent-defaults`, `docs-lint`, `budgets`, `registry`, `soak`, …). Run with
  `cargo run -p xtask -- <subcommand>`.
- `packages/` — the TypeScript side: `extension` (WXT WebExtension),
  `raycast` (Raycast extension), `client`, `adapters`, `testkit`.
- `docs/milestones/` — one self-contained work order per milestone
  (`M0.md`…`M218.md`), plus `docs/adr/`, `docs/asp.md`, `docs/protocol/`.
- `scripts/` — operational scripts (`deploy-local.sh`, `sync-locales.mjs`,
  `sync-version.mjs`, `live-logs.sh`, …).

## 2. Build, lint & test (the gates)

The canonical gate set (run before every PR):

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
cargo test --workspace --benches
cargo run -p xtask -- codegen --check        # M6 A1: schema/client drift
cargo run -p xtask -- registry --check        # M35 A1: adapter registry drift
cargo run -p xtask -- error-lint              # M29 T2: error-handling hygiene
cargo run -p xtask -- divergent-defaults      # M108 A2: settings drift
cargo run -p xtask -- docs-lint               # M30 A2/A3: docs accuracy
cargo run -p xtask -- ci-pin                  # M3 A4: SHA-pinned actions
cargo run -p xtask -- version-check           # M31 A2: component version parity
cargo run -p xtask -- man-pages --check       # M19 T3: generated man pages fresh
pnpm run check:sync                           # locale + version sync

# macOS native suites (run on the macOS CI runners)
swift test --package-path packages/swift-client
xcodebuild -project apps/ContextBraid/ContextBraid.xcodeproj -scheme ContextBraid -configuration Debug -destination 'platform=macOS' -derivedDataPath /tmp/contextbraid-derived CODE_SIGNING_ALLOWED=NO test
xcodebuild -project safari-app/ContextBraid.xcodeproj -scheme ContextBraidExtension -configuration Debug -destination 'platform=macOS' -derivedDataPath /tmp/safari-derived CODE_SIGNING_ALLOWED=NO test
xcodebuild -project safari-app/ContextBraid.xcodeproj -scheme ContextBraid -configuration Debug -destination 'platform=macOS' -derivedDataPath /tmp/safari-derived CODE_SIGNING_ALLOWED=NO build

# Standalone app budget report + gate (M128)
scripts/measure-app-metrics.sh /tmp/contextbraid-derived/Build/Products/Debug/ContextBraid.app perf/last-appmetrics.json
cargo run -q -p xtask -- budgets --check-app --metrics perf/last-appmetrics.json
```

`just check` runs the Rust + xtask subset; `just test` adds the browser/unit
suites. Workspace clippy is `deny` (`unwrap`/`expect`/`panic`/`todo` forbidden,
`pedantic` on) — see `[workspace.lints.clippy]` in `Cargo.toml`. No
`#[allow]`/`#![allow]`/`#[expect]` outside the lints config; a suppression that
is genuinely needed lives in `[lints.clippy]` with a rationale comment (the M0
gate convention).

## 3. Running on Linux vs macOS

ContextBraid ships a macOS daemon (AppKit/CoreGraphics/UNUserNotificationCenter
behind `cfg(target_os = "macos")`), so only the **platform-independent subset**
runs on Linux:

- ✅ `cargo fmt` / `cargo clippy` / `cargo test --workspace` (the `FakePlatform`
  impl covers the deterministic subset; macOS-specific tests are `cfg`-gated).
- ✅ every `xtask` drift gate (`codegen --check`, `docs-lint`, `error-lint`,
  `divergent-defaults`, `registry --check`, `ci-pin`, `version-check`,
  `man-pages --check`, `budgets --check`).
- ✅ `cargo run -p xtask -- docs-lint` (this is why the docs-accuracy gate reads
  code constants live, not the macOS runtime).
- ⛔ `pnpm` browser/Raycast suites, `just deploy-local`, codesign, notarization,
  and the macOS E2E (`packages/extension` Playwright) need macOS.

CI runs the workspace tests plus the xtask gates on the macOS runner; the
JS suites run on Ubuntu and the native Swift/Xcode suites run on macOS.

## 4. Picking the next milestone

1. Read `ROADMAP.md` §7 (phases) and §11 (agent protocol), then open the
   milestone files in `docs/milestones/`.
2. A milestone is eligible only when its **Depends on** list is already shipped
   (check the code, not just the status line — status can lag). Skip items that
   are merely bugfixes/chores; pick the earliest net-new capability or
   architectural seam.
3. One milestone per PR train. Branch `m<NN>/<short-slug>` (or `feat/…` for the
   ship flow). Write a 10–20 line plan as the PR description.
4. Test first: add a failing test that pins the milestone's acceptance criterion
   (quote the `ROADMAP.md` line), then implement. Prefer deterministic fakes
   over sleeps.
5. Run the gates above, append a `## Completion notes` section to the milestone
   file, and flip its status to ✅.

## 5. Conventions

- **Untrusted content is data** (INV-11): page text, archives, patches,
  filenames, MCP/plugin output are never executed, interpolated into a shell,
  or followed as instructions.
- **Zero telemetry by default** (INV-08): no network egress except
  user-configured forges/drop endpoints, the adapter registry fetch, and updater
  feeds. Any new destination updates `PRIVACY.md`.
- **Bounded resources** (INV-13): every cache/queue/map/log has a cap and
  eviction; soak tests verify flat memory/fds/threads.
- **Localized strings** (INV-07): every user-facing string goes through Lingui
  (`t`/`plural`); `pnpm run i18n:check` reports `0 missing` across the 14 locales (M122 wave 1).
- **Commits**: Conventional Commits (`feat:`/`fix:`/`docs:`/…); the release
   notes are generated from them (M31).

## 6. Getting help

- Architecture: [`AGENTS.md`](./AGENTS.md) §1.
- Invariants: [`ROADMAP.md`](./ROADMAP.md) §12 (each maps to a named test,
  enforced by `cargo run -p xtask -- docs-lint`).
- Release flow: [`docs/releasing.md`](./docs/releasing.md).
- Privacy: [`PRIVACY.md`](./PRIVACY.md).
