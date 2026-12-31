set shell := ["zsh", "-cu"]

test: test-rust test-browser test-unit

test-rust:
    cargo nextest run --workspace

test-browser:
    pnpm --filter @context-braid/extension test:browser

test-unit:
    pnpm --filter @context-braid/extension test:unit

test-e2e: build
    pnpm --filter @context-braid/extension test:e2e

sync-check:
    pnpm run check:sync

# M123 (`docs/milestones/M123.md`): regenerate + gate the design tokens —
# the generated Swift/TS constants stay fresh (A1) and the glyph/parity
# lint passes (A2); the pipeline unit tests run with `pnpm run design:test`.
design-check:
    pnpm run design:check
    pnpm run design:test

build: sync-check
    cargo build --workspace
    pnpm --filter @context-braid/extension build
    pnpm --filter @context-braid/extension build:firefox

screenshots:
    ./scripts/capture-store-screenshots.sh

icons:
    ./scripts/sync-icons.sh

# M30 A1 (`docs/milestones/M30.md`): a fresh clone + `just check` works on a
# clean Mac and on the platform-independent Ubuntu subset (cargo + xtask
# gates). The pnpm/browser suites are separate (`just test`, `just sync-check`)
# so a Linux box without Node still runs the Rust signal.
check: docs-lint version-check
    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets --all-features -- -D warnings
    cargo test --workspace --all-features
    cargo test --workspace --benches
    cargo run -p xtask -- codegen --check
    cargo run -p xtask -- registry --check
    cargo run -p xtask -- error-lint
    cargo run -p xtask -- divergent-defaults
    cargo run -p xtask -- ci-pin
    cargo run -p xtask -- man-pages --check

# M30 T2: rebuild + swap the launchd-managed daemon binary (macOS only).
deploy-local:
    ./scripts/deploy-local.sh

# M30 A2/A3: the docs-accuracy drift gate — constants cited in docs match code,
# every invariant maps to a named test, deploy snippet externalized.
docs-lint:
    cargo run -p xtask -- docs-lint

# M31 A2: the version-parity gate — every component version matches the Cargo
# workspace version the release PR sets.
version-check:
    cargo run -p xtask -- version-check

# M31 T3 (`docs/milestones/M31.md`): the release banner stays an optional,
# scripted, non-blocking step — `just banner vX.Y.Z` imports the Google Stitch
# banner from ~/Downloads via Apple Vision OCR
# (scripts/import-release-banner.sh, renamed to docs/releases/banner-vX.Y.Z.png)
# and never gates the release train.
banner version *args:
    ./scripts/import-release-banner.sh "{{version}}" {{args}}

# M26 fixture capture (`docs/milestones/M26.md` T1): refresh the sanitized
# fixture corpus (`packages/extension/tests/fixtures/`) from the mock agent
# sites and re-pin the manifest ground truth.
fixtures:
    pnpm --filter @context-braid/extension fixtures:capture
