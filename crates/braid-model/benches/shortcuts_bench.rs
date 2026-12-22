//! Global-shortcut benchmark (M98, `docs/milestones/M98.md`): pins the cost
//! of the seams the shortcuts pane and the daemon's `shortcuts.set` drive —
//! the accelerator grammar round trip (the recorder formats every captured
//! key event; the daemon parses every binding it validates) and the
//! comment-preserving document edit (the per-binding write, the
//! `config_bench` discipline). Runs with
//! `cargo test -p braid-model --bench shortcuts_bench`.

use braid_model::config_v2::set_shortcut_binding;
use braid_model::shortcuts::{Accelerator, HotKeyAction, find_duplicate_bindings};
use std::collections::BTreeMap;
use std::time::Instant;

const DOCUMENT: &str = r#"# ContextBraid configuration.
schema_version = 2

[privacy]
auto_download_zip = true

[shortcuts.global]
"open_cockpit" = "Alt+Cmd+C"
"cycle_project" = "Ctrl+Alt+Shift+Cmd+Right"
"#;

fn main() {
    let iterations = 10_000u32;

    // The grammar round trip: parse (normalize) → canonical format. The
    // recorder runs this per captured key event; the daemon runs it per
    // binding it validates (the describe's duplicate scan included).
    let samples = [
        "Cmd+Alt+K",
        "Ctrl+Alt+Shift+Cmd+F9",
        "Alt+Cmd+Space",
        "Shift+Ctrl+P",
    ];
    let started = Instant::now();
    let mut canonical = String::new();
    let sample_len = u32::try_from(samples.len()).unwrap_or(u32::MAX);
    for i in 0..iterations {
        let text = samples[usize::try_from(i % sample_len).unwrap_or(0)];
        let acc = Accelerator::parse(text).unwrap_or_else(|err| {
            eprintln!("the grammar rejected a sample: {err}");
            std::process::exit(1);
        });
        canonical = acc.to_string();
    }
    let per_round_trip = started.elapsed().as_secs_f64() * 1_000_000.0 / f64::from(iterations);
    println!(
        "M98 accelerator round trip: {per_round_trip:.3} µs/call (last: {canonical}; \
         budget: ≪ 100 ms interaction floor)"
    );

    // The duplicate scan over a full binding map — the describe's
    // conflict derivation and the set path's A2 gate.
    let mut bindings: BTreeMap<String, String> = BTreeMap::new();
    for action in HotKeyAction::ALL {
        bindings.insert(
            action.as_str().to_string(),
            format!("Alt+Cmd+{}", action.as_str().chars().next().unwrap_or('X')),
        );
    }
    let started = Instant::now();
    let mut dup: Option<(HotKeyAction, HotKeyAction)> = None;
    for _ in 0..iterations {
        dup = find_duplicate_bindings(&bindings);
    }
    let per_scan = started.elapsed().as_secs_f64() * 1_000_000.0 / f64::from(iterations);
    println!(
        "M98 duplicate scan ({} bindings): {per_scan:.3} µs/call (conflict: {:?})",
        bindings.len(),
        dup.is_none()
    );

    // The document edit — the `shortcuts.set` write path's blocking half
    // (upsert + conflict validation + loader re-parse).
    let action_count = u32::try_from(HotKeyAction::ALL.len()).unwrap_or(u32::MAX);
    let started = Instant::now();
    for i in 0..iterations {
        let action = HotKeyAction::ALL[usize::try_from(i % action_count).unwrap_or(0)];
        let _ = set_shortcut_binding(
            DOCUMENT,
            action.as_str(),
            Some(&format!("Alt+Shift+Cmd+{}", i % 10)),
        )
        .unwrap_or_else(|err| {
            eprintln!("the edit rejected a sample: {err:#}");
            std::process::exit(1);
        });
    }
    let per_edit = started.elapsed().as_secs_f64() * 1_000_000.0 / f64::from(iterations);
    println!(
        "M98 document edit (upsert+validate): {per_edit:.3} µs/call (budget: ≪ 200 ms, \
         the config_bench discipline)"
    );
}
