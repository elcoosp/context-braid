//! `xtask` library target — exposes the drift-gate modules so examples,
//! benchmarks and the binary share one implementation.
//!
//! The binary (`src/main.rs`) dispatches the subcommands; this lib surfaces
//! the rule-based gates (`docs_lint`, and `version_check` from M31) so a
//! reviewer can `cargo run -p xtask --example docs_lint_demo` or
//! `cargo bench -p xtask` and exercise the same code the CI step does.

pub mod docs_lint;
// M27 (`docs/milestones/M27.md`): the budgets gate. It lives in the lib target
// since M164 so the certification module reads the same `[budgets.*]` table
// the PR gates enforce (`perf_certification` builds on `Budgets`).
pub mod budgets;
pub mod version_check;
// M161 (`docs/milestones/M161.md`): the audit-package gate lives in the lib
// target like `docs_lint` — the CI step (`audit-package --check`), the verb
// in `main.rs` and the acceptance tests share one implementation.
pub mod audit_package;
#[cfg(test)]
mod audit_package_tests;
// M162 (`docs/milestones/M162.md`): the security-findings SLA triage gate
// and the A1/A2 disclosure pins, wired like `audit_package`.
pub mod security_findings;
#[cfg(test)]
mod security_findings_tests;
// M164 (`docs/milestones/M164.md`): the reference-machine certification gate
// and the A2 public performance page, wired like `security_findings`.
pub mod perf_certification;
#[cfg(test)]
mod perf_certification_tests;
