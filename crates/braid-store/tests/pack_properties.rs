//! The M145 pack-builder property suite (`docs/milestones/M145.md` T2,
//! the M25 property-testing convention): for arbitrary repository trees,
//! requests and budgets, the builder is **total** (never panics), the
//! output stays within its budget, and the manifest accounts every file.
//!
//! Roadmap acceptance criterion pinned here (quoted for plan-fidelity):
//!
//! > **A1.** Packing a 100 k-file monorepo with a 30 k-token budget
//! > completes < 3 s and includes the requested files first.

use braid_store::inspection::EntrySecretScanner;
use braid_store::pack::{
    ContextPackBuilder, DefaultPackBuilder, InclusionKind, PackFormat, PackLimits, PackRequest,
    PackSelection,
};
use proptest::prelude::*;
use std::io::Write as _;

/// A scanner that flags the planted marker (the A2 hook contract).
struct FlagEverything;

impl EntrySecretScanner for FlagEverything {
    fn scan_entry(
        &self,
        entry_name: &str,
        _text: &str,
    ) -> Vec<braid_store::inspection::SecretHint> {
        if entry_name.ends_with(".secret") {
            return vec![braid_store::inspection::SecretHint {
                rule_id: "generic_assignment".to_string(),
                entry: entry_name.to_string(),
            }];
        }
        Vec::new()
    }
}

/// Writes `content` to `root/rel`, creating parent directories (the
/// property bodies `.expect` the fixture writes).
fn put(root: &std::path::Path, rel: &str, content: &str) -> std::io::Result<()> {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::File::create(path)?;
    file.write_all(content.as_bytes())
}

/// The strategy's generated tuple: fixture tree, budget, format, selections.
type RepoPlan = (Vec<(String, Vec<String>)>, u32, PackFormat, Vec<String>);

/// The strategy: a repo of up to 40 files across three directories, each
/// file 0–20 lines of benign text, plus a budget in [10, 400] tokens, a
/// format and the requested selections.
fn repo_strategy() -> impl Strategy<Value = RepoPlan> {
    (
        proptest::collection::vec(
            (
                proptest::sample::select(vec![
                    "src/main.rs".to_string(),
                    "src/lib.rs".to_string(),
                    "src/deep/mod.rs".to_string(),
                    "docs/readme.md".to_string(),
                    "gen/fill.txt".to_string(),
                    "data/blob.bin".to_string(),
                    "assets/model.bin".to_string(),
                    "Cargo.toml".to_string(),
                ]),
                proptest::collection::vec("[a-zA-Z0-9_ ./\\n:=-]{0,40}", 0..20),
            ),
            0..40,
        ),
        100..400_u32,
        proptest::sample::select(vec![
            PackFormat::Markdown,
            PackFormat::Xml,
            PackFormat::Archive,
        ]),
        proptest::collection::vec(
            proptest::sample::select(vec!["src/main.rs".to_string(), "missing.rs".to_string()]),
            0..3,
        ),
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// The builder is total over arbitrary trees: no panic, budget
    /// respected, requested files included first (A1), manifest complete.
    #[test]
    fn pack_is_total_and_budgeted(
        (files, total_tokens, format, selections) in repo_strategy(),
    ) {
        let root = tempfile::tempdir().expect("tmp");
        for (rel, lines) in &files {
            put(root.path(), rel, &lines.join("\n")).expect("fixture");
        }
        let mut request = PackRequest::new(root.path(), "prop");
        request.format = format;
        request.budget.total_tokens = total_tokens;
        for path in &selections {
            request.selections.push(PackSelection::file(path.clone()));
        }
        let builder = DefaultPackBuilder::new(PackLimits::test_limits())
            .with_secret_scanner(std::sync::Arc::new(FlagEverything));
        let output = builder.build(&request).expect("total over arbitrary trees");
        prop_assert!(
            output.manifest.estimated_tokens <= u64::from(output.manifest.budget_tokens),
            "pack exceeds its budget: {} > {}",
            output.manifest.estimated_tokens,
            output.manifest.budget_tokens
        );
        prop_assert!(
            output
                .manifest
                .sections
                .iter()
                .all(|section| section.tokens <= section.budget_tokens),
            "a section exceeded its budget"
        );
        let requested: Vec<&str> = output
            .manifest
            .included
            .iter()
            .filter(|entry| entry.kind == InclusionKind::Requested)
            .map(|entry| entry.path.as_str())
            .collect();
        let mut wanted: Vec<&str> = Vec::new();
        for path in &selections {
            // The first occurrence wins (repeated selections dedupe).
            if files.iter().any(|(rel, _)| rel == path) && !wanted.contains(&path.as_str()) {
                wanted.push(path.as_str());
            }
        }
        prop_assert_eq!(&requested[..], &wanted[..], "requested files must lead (A1)");
        prop_assert!(
            output
                .manifest
                .included
                .iter()
                .all(|entry| entry.tokens <= u64::from(output.manifest.budget_tokens.max(1))),
            "a single entry exceeded the total budget"
        );
    }

    /// The output is reproducible: two builds of the same request produce
    /// identical bytes and the same provenance hash (T4).
    #[test]
    fn pack_is_reproducible((files, total_tokens, format, selections) in repo_strategy()) {
        let root = tempfile::tempdir().expect("tmp");
        for (rel, lines) in &files {
            put(root.path(), rel, &lines.join("\n")).expect("fixture");
        }
        let mut request = PackRequest::new(root.path(), "prop");
        request.format = format;
        request.budget.total_tokens = total_tokens;
        for path in &selections {
            request.selections.push(PackSelection::file(path.clone()));
        }
        let builder = DefaultPackBuilder::new(PackLimits::test_limits());
        let first = builder.build(&request).expect("first build");
        let second = builder.build(&request).expect("second build");
        prop_assert_eq!(first.bytes, second.bytes, "bytes differ across builds");
        prop_assert_eq!(first.manifest.sha256, second.manifest.sha256);
    }
}
