//! `xtask` library target — exposes the drift-gate modules so examples,
//! benchmarks and the binary share one implementation.
//!
//! The binary (`src/main.rs`) dispatches the subcommands; this lib surfaces
//! the rule-based gates (`docs_lint`, and `version_check` from M31) so a
//! reviewer can `cargo run -p xtask --example docs_lint_demo` or
//! `cargo bench -p xtask` and exercise the same code the CI step does.

pub mod docs_lint;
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
