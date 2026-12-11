//! M30 A2/A3 demo — how the docs-accuracy gate reasons.
//!
//! Runs as `cargo run -p xtask --example docs_lint_demo`. It builds the
//! default [`DocsLintRunner`] rule set over the real workspace and prints one
//! line per finding (or `ok` when the tree is clean) — the same verdict the
//! `cargo run -p xtask -- docs-lint` CI step reaches, laid out so the
//! constant / deploy-snippet / invariant→test rules are visible to reviewers.
//!
//! The constants are read live from code (`Cargo.toml`, the locale dirs), so
//! this demo drifts with the code exactly the way the gate does.

use std::path::PathBuf;

use xtask::docs_lint::{DocsLintRunner, LintCtx};

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map_or_else(|| PathBuf::from("."), std::path::Path::to_path_buf);
    let ctx = LintCtx { root: &root };
    let findings = DocsLintRunner::new().run(&ctx);
    if findings.is_empty() {
        println!(
            "docs-lint: ok — constants match code, every invariant maps to a named test, deploy snippet externalized"
        );
        return;
    }
    println!("docs-lint: {} finding(s) (M30 A2/A3):", findings.len());
    for finding in &findings {
        println!(
            "  {}:{}: [{}] {}",
            finding.file, finding.line, finding.rule, finding.reason
        );
    }
}
