//! Configuration-v2 benchmark (M14, `docs/milestones/M14.md`): pins the cost
//! of the hot-reload path (A2's 200 ms budget) — layered load + migration +
//! comment-preserving edit. Runs with
//! `cargo test -p braid-model --bench config_bench`.

use braid_model::config_v2::{
    ConfigV2, RuntimeOverrides, load_layered_for_paths, migrate_v1_to_v2, parse_config_document,
    reset_sections_document, set_value_preserving,
};
use std::time::Instant;

const GOLDEN_V1: &str = r#"# ContextBraid configuration.
auto_download_zip = false

[repos]
root_dir = "~/Documents/Repos"
ignore = [".git", "node_modules", "target"]

[daemon]
socket_path = "/tmp/braid.sock"
protocol_v1_shim = true

[editor]
favorite = "zed"

[notifications]
notify_when_focused = false
min_working_ms = 1200
"#;

fn main() {
    let iterations = 1_000u32;

    // Layered load (defaults + user file parse + merge) — the watcher's
    // per-change cost.
    let dir = tempfile::tempdir().unwrap_or_else(|_err| std::process::exit(1));
    let path = dir.path().join("config.toml");
    std::fs::write(&path, GOLDEN_V1).unwrap_or_else(|_err| std::process::exit(1));
    let runtime = RuntimeOverrides::default();
    let started = Instant::now();
    for _ in 0..iterations {
        let report = load_layered_for_paths(None, &path, &runtime)
            .unwrap_or_else(|_err| std::process::exit(1));
        let _ = report.effective_config(&runtime);
    }
    let per_load = started.elapsed().as_secs_f64() * 1_000_000.0 / f64::from(iterations);
    println!("M14 layered load: {per_load:.1} µs/load (budget: ≪ 200 ms)");

    // v1 → v2 migration (one-time, but bounded by the same discipline).
    let started = Instant::now();
    for _ in 0..iterations {
        let _ = migrate_v1_to_v2(GOLDEN_V1).unwrap_or_else(|_err| std::process::exit(1));
    }
    let per_migrate = started.elapsed().as_secs_f64() * 1_000_000.0 / f64::from(iterations);
    println!("M14 v1→v2 migration: {per_migrate:.1} µs/document");

    // Comment-preserving dotted edit (braid config set / daemon persist).
    let v2 = migrate_v1_to_v2(GOLDEN_V1)
        .unwrap_or_else(|_err| std::process::exit(1))
        .0;
    let started = Instant::now();
    for _ in 0..iterations {
        let _ = set_value_preserving(&v2, "notifications.min_working_ms", "2400")
            .unwrap_or_else(|_err| std::process::exit(1));
    }
    let per_edit = started.elapsed().as_secs_f64() * 1_000_000.0 / f64::from(iterations);
    println!("M14 comment-preserving edit: {per_edit:.1} µs/edit");

    // Full re-serialization (the whole-document persist path).
    let config = ConfigV2::parse(&v2).unwrap_or_else(|_err| std::process::exit(1));
    let started = Instant::now();
    for _ in 0..iterations {
        let _ = config
            .to_toml()
            .unwrap_or_else(|_err| std::process::exit(1));
    }
    let per_serialize = started.elapsed().as_secs_f64() * 1_000_000.0 / f64::from(iterations);
    println!("M14 whole-document serialize: {per_serialize:.1} µs/document");

    // M96 slice 3 (`docs/milestones/M96.md` T4): the settings document
    // seam's per-request cost — the import parse+validate and the reset
    // section edit, the same budget discipline the reload path pins above.
    let started = Instant::now();
    for _ in 0..iterations {
        let _ = parse_config_document(&v2).unwrap_or_else(|_err| std::process::exit(1));
    }
    let per_import = started.elapsed().as_secs_f64() * 1_000_000.0 / f64::from(iterations);
    println!("M96 import parse+validate: {per_import:.1} µs/document");

    let started = Instant::now();
    for _ in 0..iterations {
        let _ =
            reset_sections_document(&v2, &["privacy"]).unwrap_or_else(|_err| std::process::exit(1));
    }
    let per_reset = started.elapsed().as_secs_f64() * 1_000_000.0 / f64::from(iterations);
    println!("M96 section reset edit: {per_reset:.1} µs/document");
}
