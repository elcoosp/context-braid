//! M108 A2 demo — how the divergent-defaults gate reasons.
//!
//! Runs as `cargo run -p xtask --example divergent_defaults_demo`. It reads
//! the Raycast preference defaults from `packages/raycast/package.json`,
//! reads the daemon-owned defaults live from `ConfigV2::default()`, and
//! prints `ok` / `DIVERGENT` for each mapped preference — the same verdict
//! the `cargo run -p xtask -- divergent-defaults` CI step reaches, laid out
//! one line per preference so the mapping table is visible to reviewers.
//!
//! The daemon default is never hard-coded here: it is read live from
//! `braid_model::config_v2::ConfigV2`, so this demo drifts with the daemon
//! exactly the way the gate does.

use braid_model::config_v2::ConfigV2;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// One row of the cross-check: the Raycast preference name, the daemon-owned
/// config path, and the closure that reads the daemon default.
struct Row {
    raycast_pref: &'static str,
    daemon_path: &'static str,
    daemon_default: Value,
}

/// The canonical mapping (mirrors `xtask/src/divergent_defaults.rs`). Kept
/// here as the reviewer-facing table; the gate's `known_prefs()` is the
/// enforced copy.
fn rows(daemon: &ConfigV2) -> Vec<Row> {
    vec![
        Row {
            raycast_pref: "autoDownloadZip",
            daemon_path: "privacy.auto_download_zip",
            daemon_default: Value::Bool(daemon.privacy.auto_download_zip),
        },
        Row {
            raycast_pref: "notifyWhenFocused",
            daemon_path: "notifications.notify_when_focused",
            daemon_default: Value::Bool(daemon.notifications.notify_when_focused),
        },
        Row {
            raycast_pref: "favoriteEditor",
            daemon_path: "editors.favorite",
            daemon_default: Value::String(daemon.editors.favorite.clone()),
        },
    ]
}

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    let path = root.join("packages/raycast/package.json");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) => {
            eprintln!("could not read {}: {err}", path.display());
            std::process::exit(1);
        }
    };
    let doc: Value = match serde_json::from_str(&text) {
        Ok(doc) => doc,
        Err(err) => {
            eprintln!("could not parse {}: {err}", path.display());
            std::process::exit(1);
        }
    };
    let empty = Vec::new();
    let prefs = doc
        .get("preferences")
        .and_then(Value::as_array)
        .unwrap_or(&empty);

    let daemon = ConfigV2::default();
    println!("M108 A2 — divergent-defaults gate");
    println!("daemon = ConfigV2::default(); raycast = {}", path.display());
    println!();
    let mut divergent = 0_u32;
    for row in rows(&daemon) {
        let raycast_default = prefs
            .iter()
            .find(|pref| pref.get("name").and_then(Value::as_str) == Some(row.raycast_pref))
            .and_then(|pref| pref.get("default"));
        let verdict = match raycast_default {
            Some(value) if value == &row.daemon_default => "ok",
            Some(value) => {
                divergent += 1;
                eprintln!(
                    "  DIVERGENT  {raycast}: package.json = {} but ConfigV2 `{path}` = {}",
                    serde_json::to_string(value).unwrap_or_default(),
                    serde_json::to_string(&row.daemon_default).unwrap_or_default(),
                    raycast = row.raycast_pref,
                    path = row.daemon_path,
                );
                "DIVERGENT"
            }
            None => "missing",
        };
        if verdict != "DIVERGENT" {
            println!(
                "  {verdict:<9}  {raycast:<20} ConfigV2 `{path}` = {value}",
                raycast = row.raycast_pref,
                path = row.daemon_path,
                value = serde_json::to_string(&row.daemon_default).unwrap_or_default(),
            );
        }
    }
    println!();
    if divergent == 0 {
        println!(
            "ok: 0 divergences — `cargo run -p xtask -- divergent-defaults` enforces this in CI"
        );
    } else {
        eprintln!("{divergent} divergence(s) — the CI gate would fail");
        std::process::exit(1);
    }
}
