//! `xtask` library target — exposes the drift-gate modules so examples,
//! benchmarks and the binary share one implementation.
//!
//! The binary (`src/main.rs`) dispatches the subcommands; this lib surfaces
//! the rule-based gates (`docs_lint`, and `version_check` from M31) so a
//! reviewer can `cargo run -p xtask --example docs_lint_demo` or
//! `cargo bench -p xtask` and exercise the same code the CI step does.

pub mod docs_lint;
pub mod version_check;
