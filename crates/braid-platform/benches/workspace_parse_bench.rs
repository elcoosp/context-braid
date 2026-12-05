//! VS Code `storage.json` parser benchmark (M25, `docs/milestones/M25.md`):
//! pins the cost of the extracted platform-independent parser seam on
//! realistic document shapes — the scan runs per editor probe on every
//! workspace refresh. Runs with
//! `cargo test -p braid-platform --bench workspace_parse_bench` (harness-free,
//! prints one line). Budget enforcement arrives with M27.

use braid_platform::workspace_parse::opened_windows_from_storage_json;
use std::fmt::Write as _;
use std::time::Instant;

/// A storage.json in the shape VS Code writes: 64 opened windows, every
/// third one remote (`vscode-remote`), plus percent-encoded folder names.
fn synthetic_document(windows: usize) -> String {
    let mut doc = String::from(r#"{"windowsState":{"openedWindows":["#);
    for index in 0..windows {
        if index > 0 {
            doc.push(',');
        }
        if index % 3 == 0 {
            doc.push_str(r#"{"folder":"file:///vscode-remote/ssh-remote%2Bhost/repos/remote"}"#);
        } else {
            // write! avoids a per-window intermediate allocation.
            let _ = write!(doc, r#"{{"folder":"file:///repos/repo-{index}%20lab"}}"#);
        }
    }
    doc.push_str("]}}");
    doc
}

fn main() {
    const ITERATIONS: usize = 2_000;
    let document = synthetic_document(64);
    let root = std::path::Path::new("/repos");
    let started = Instant::now();
    let mut total = 0usize;
    for _ in 0..ITERATIONS {
        total += opened_windows_from_storage_json(&document, root).len();
    }
    let elapsed = started.elapsed();
    std::hint::black_box(total);
    let per_parse_us =
        elapsed.as_secs_f64() * 1_000_000.0 / f64::from(u32::try_from(ITERATIONS).unwrap_or(1));
    println!(
        "workspace_parse_bench: {ITERATIONS} parses of a 64-window document in {elapsed:.1?} ({per_parse_us:.1} us/parse)"
    );
}
