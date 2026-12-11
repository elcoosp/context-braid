<!--
  M30 T3: the PR template every ContextBraid pull request fills in. One
  milestone per PR train; the reviewer-facing description lives in the body.
-->
## Roadmap mapping

- Milestone: `M<NN>` — [`docs/milestones/M<NN>.md`](../docs/milestones/M<NN>.md)
- Acceptance criterion pinned by the first failing test (quote the `ROADMAP.md`
  / milestone line):
  > _paste the pinned line here_
- Why this milestone next (earliest eligible, deps shipped, not a chore):

## What changed

- Capability / seam:
- Modules / traits / APIs touched (+ new seams, paths):
- Tests + bench evidence (commands and results):
- Docs drift fixed / micro-debt cleaned (files):

## Gates run

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --workspace --all-targets --all-features -- -D warnings`
- [ ] `cargo test --workspace --all-features`
- [ ] `cargo test --workspace --benches`
- [ ] `cargo run -p xtask -- docs-lint` (and the rest of the xtask gate set)
- [ ] No new `#[allow]`/`#![allow]`/`#[expect]` outside `[lints.clippy]`
- [ ] Invariants in `ROADMAP.md` §12 still hold; `PRIVACY.md` updated if any
      new network destination / permission / data field.

## Examples / how to run

_New `examples/` (if any) and the one-line command to run them._

## Remaining gaps / risks
