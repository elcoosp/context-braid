//! Source-file size budget.
//!
//! Pins the roadmap acceptance criterion from `docs/milestones/M1.md`:
//!
//! > **A3.** Largest Rust source file is < 600 lines.
//!
//! The restructure split the 1,480-line `macos.rs` into cohesive modules; this
//! test keeps every first-party source, test, bench and example file under the
//! budget so the split cannot silently regress.

use std::fs;
use std::path::{Path, PathBuf};

const MAX_LINES: usize = 600;

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn workspace_rust_sources_stay_under_the_line_budget() {
    let crates_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map_or_else(std::path::PathBuf::new, std::path::Path::to_path_buf);
    let mut files = Vec::new();
    collect_rs_files(&crates_dir, &mut files);
    assert!(files.len() > 10, "workspace sources should be discovered");

    let mut oversized = Vec::new();
    for path in &files {
        // Generated modules (`*.gen.rs`, emitted by `cargo run -p xtask --
        // codegen`) are not first-party source: their shape belongs to the
        // codegen, and hand-splitting them would be overwritten on the next
        // regeneration. The budget guards hand-written code only.
        if path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().ends_with(".gen.rs"))
        {
            continue;
        }
        let Ok(content) = fs::read_to_string(path) else {
            continue;
        };
        let lines = content.lines().count();
        if lines >= MAX_LINES {
            oversized.push(format!("{}: {lines} lines", path.display()));
        }
    }
    assert!(
        oversized.is_empty(),
        "M1 A3 violated — files at or above {MAX_LINES} lines:\n  {}",
        oversized.join("\n  ")
    );
}
