//! VS Code `storage.json` parser benchmark (M25, `docs/milestones/M25.md`):
//! pins the cost of the extracted platform-independent parser seam on
//! realistic document shapes — the scan runs per editor probe on every
//! workspace refresh. Runs with
//! `cargo test -p braid-platform --bench workspace_parse_bench` (harness-free,
//! prints one line). Budget enforcement arrives with M27.
//!
//! M62 (`docs/milestones/M62.md`) pins **A3** on the same harness: "Discovery
//! cost < 5 ms per refresh (cached by mtime)" — the warm loop exercises the
//! mtime cache exactly as a workspace refresh does and fails the bench when
//! a cached refresh exceeds the budget.

use braid_platform::workspace_parse::{
    WorkspaceFileCache, opened_windows_from_storage_json, workspace_mapping_from_value,
};
use std::fmt::Write as _;
use std::time::{Duration, Instant};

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

    // M62: the full mapping (local repos + remote sessions) on the same
    // document shape.
    let value: serde_json::Value = serde_json::from_str(&document).unwrap_or_default();
    let started = Instant::now();
    let mut mapped = 0usize;
    for _ in 0..ITERATIONS {
        let mapping = workspace_mapping_from_value(&value, root);
        mapped += mapping.local.len() + mapping.remote.len();
    }
    let elapsed = started.elapsed();
    std::hint::black_box(mapped);
    let per_map_us =
        elapsed.as_secs_f64() * 1_000_000.0 / f64::from(u32::try_from(ITERATIONS).unwrap_or(1));
    println!(
        "workspace_mapping_bench: {ITERATIONS} mappings of a 64-window document in {elapsed:.1?} ({per_map_us:.1} us/map)"
    );

    // M62 A3: a cached refresh must stay under the 5 ms budget. The cache
    // serves a real file whose mtime never changes between refreshes.
    let dir = tempfile::Builder::new()
        .prefix("m62bench")
        .tempdir()
        .unwrap_or_else(|_err| std::process::exit(1));
    let storage = dir.path().join("storage.json");
    std::fs::write(&storage, &document).unwrap_or_else(|_err| std::process::exit(1));
    let mut cache = WorkspaceFileCache::new();
    let cold_started = Instant::now();
    std::hint::black_box(cache.mapping_for(&storage, root));
    let cold = cold_started.elapsed();
    let warm_started = Instant::now();
    let mut warm_total = 0usize;
    for _ in 0..ITERATIONS {
        warm_total += cache.mapping_for(&storage, root).local.len();
    }
    let warm = warm_started.elapsed();
    std::hint::black_box(warm_total);
    let per_warm_us =
        warm.as_secs_f64() * 1_000_000.0 / f64::from(u32::try_from(ITERATIONS).unwrap_or(1));
    println!(
        "workspace_cache_bench (M62 A3): cold parse {cold:.1?}; {ITERATIONS} cached refreshes in {warm:.1?} ({per_warm_us:.1} us/refresh)"
    );
    // The budget the plan pins, per refresh: a cached refresh costs well
    // under 5 ms.
    let per_refresh = warm / u32::try_from(ITERATIONS).unwrap_or(1);
    assert!(
        per_refresh < Duration::from_millis(5),
        "M62 A3 violated: a cached refresh took {per_refresh:.1?} (> 5 ms)"
    );
}
