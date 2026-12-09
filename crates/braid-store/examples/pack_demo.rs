//! The M145 context-pack demo (`docs/milestones/M145.md`): builds a pack
//! from a throwaway fixture repo — requested files first, budgeted
//! sections, secret scrubbing on — and prints the manifest accounting.
//!
//! Run: `cargo run -p braid-store --example pack_demo`

use braid_store::pack::{
    ContextPackBuilder, DefaultPackBuilder, PackFormat, PackLimits, PackRequest, PackSelection,
};
use std::io::Write as _;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    // A tiny fixture "repo": a key file, two sources with symbols, an
    // ignored build dir and a planted secret the scanner must catch.
    let fixture = [
        (
            "Cargo.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        ),
        (
            "src/main.rs",
            "fn alpha() -> u32 {\n    1\n}\n\nstruct Beta;\n",
        ),
        ("src/lib.rs", "pub mod main;\npub fn gamma() {}\n"),
        ("src/secret.env", "TOKEN=super-secret-demo-value\n"),
        ("build/out.txt", "generated\n"),
        (".gitignore", "build/\n"),
    ];
    for (rel, content) in fixture {
        let path = root.path().join(rel);
        std::fs::create_dir_all(path.parent().ok_or("fixture parent")?)?;
        let mut file = std::fs::File::create(path)?;
        file.write_all(content.as_bytes())?;
    }

    // The scanner adapter (the daemon wires the M85 scanner the same way
    // it does for the M134 archive inspector).
    struct DemoScanner;
    impl braid_store::inspection::EntrySecretScanner for DemoScanner {
        fn scan_entry(
            &self,
            entry_name: &str,
            text: &str,
        ) -> Vec<braid_store::inspection::SecretHint> {
            if text.contains("super-secret") {
                return vec![braid_store::inspection::SecretHint {
                    rule_id: "demo_secret".to_string(),
                    entry: entry_name.to_string(),
                }];
            }
            Vec::new()
        }
    }

    let mut request = PackRequest::new(root.path(), "demo-repo");
    request.format = PackFormat::Markdown;
    request.budget.total_tokens = 900;
    request
        .selections
        .push(PackSelection::file("src/main.rs".to_string()));
    let output = DefaultPackBuilder::new(PackLimits::test_limits())
        .with_secret_scanner(std::sync::Arc::new(DemoScanner))
        .build(&request)?;

    println!("pack bytes: {}", output.bytes.len());
    println!("sha256 (T4 provenance): {}", output.manifest.sha256);
    println!("estimated tokens: {}", output.manifest.estimated_tokens);
    println!("sections:");
    for section in &output.manifest.sections {
        println!(
            "  {:<9} {}/{} tokens{}",
            section.section.as_str(),
            section.tokens,
            section.budget_tokens,
            if section.truncated {
                " (truncated)"
            } else {
                ""
            }
        );
    }
    println!("included:");
    for entry in &output.manifest.included {
        println!(
            "  {:<12} {} ({} bytes, {} tokens) — {}",
            entry.path,
            entry.kind.as_str(),
            entry.bytes,
            entry.tokens,
            entry.reason()
        );
    }
    println!("excluded:");
    for exclusion in &output.manifest.excluded {
        println!(
            "  {:<12} {} ({})",
            exclusion.path,
            exclusion.reason.as_str(),
            exclusion.reason.detail()
        );
    }
    println!(
        "budget skipped: {} file(s); truncated: {}",
        output.manifest.budget_skipped, output.manifest.truncated
    );
    Ok(())
}
