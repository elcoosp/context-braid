//! Dependency-direction regression test.
//!
//! Pins the roadmap acceptance criteria from `docs/milestones/M1.md`:
//!
//! > **A2.** No crate except `braid-platform` (macOS impl) depends on `objc2*`,
//! > `core-foundation` or `libc`.
//! > **A4.** A dependency-direction test fails when a forbidden edge is introduced.
//!
//! The test resolves the workspace manifest graph with `cargo metadata`
//! (manifest-only, no compilation) and fails if any crate other than
//! `braid-platform` declares a dependency on the forbidden Apple/system set.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;

/// Packages allowed to declare Apple-framework or libc edges.
const PLATFORM_CRATE: &str = "braid-platform";

/// Forbidden dependencies for every crate except [`PLATFORM_CRATE`].
const FORBIDDEN: [&str; 9] = [
    "block2",
    "core-foundation",
    "core-foundation-sys",
    "libc",
    "objc2",
    "objc2-app-kit",
    "objc2-core-foundation",
    "objc2-foundation",
    "objc2-user-notifications",
];

fn load_workspace() -> Result<BTreeMap<String, (PathBuf, Vec<String>)>, String> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir
        .ancestors()
        .nth(2)
        .ok_or_else(|| "braid-model must live two levels below the workspace root".to_string())?
        .to_path_buf();
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let out = Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .current_dir(&workspace_root)
        .output()
        .map_err(|e| format!("cargo metadata must be runnable from the test environment: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let value: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("cargo metadata emits invalid JSON: {e}"))?;
    let member_ids: Vec<&str> = value["workspace_members"]
        .as_array()
        .ok_or_else(|| "workspace_members must be an array".to_string())?
        .iter()
        .filter_map(|id| id.as_str())
        .collect();
    let packages = value["packages"]
        .as_array()
        .ok_or_else(|| "packages must be an array".to_string())?;
    let mut members = BTreeMap::new();
    for package in packages {
        let id = package["id"].as_str().unwrap_or_default();
        if !member_ids.contains(&id) {
            continue;
        }
        let name = package["name"]
            .as_str()
            .ok_or_else(|| "package name must be a string".to_string())?
            .to_string();
        let deps = package["dependencies"]
            .as_array()
            .ok_or_else(|| "dependencies must be an array".to_string())?
            .iter()
            .filter_map(|d| d["name"].as_str())
            .map(str::to_string)
            .collect::<Vec<_>>();
        let manifest_path = package["manifest_path"]
            .as_str()
            .map_or_else(PathBuf::new, PathBuf::from);
        members.insert(name, (manifest_path, deps));
    }
    Ok(members)
}

#[test]
fn no_crate_except_platform_depends_on_apple_frameworks_or_libc() -> Result<(), String> {
    let ws = load_workspace()?;
    assert!(
        ws.contains_key(PLATFORM_CRATE),
        "workspace member `{PLATFORM_CRATE}` is missing; run the full workspace, not a single crate"
    );
    let mut violations = Vec::new();
    for (name, (manifest, deps)) in &ws {
        if name == PLATFORM_CRATE {
            continue;
        }
        for dep in deps {
            if FORBIDDEN.contains(&dep.as_str()) {
                violations.push(format!("{name} -> {dep} ({})", manifest.display()));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "forbidden dependency edges found (M1 A2: only `braid-platform` may depend on objc2*/core-foundation/libc):\n  {}",
        violations.join("\n  ")
    );
    Ok(())
}
