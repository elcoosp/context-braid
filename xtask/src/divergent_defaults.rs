//! The divergent-defaults gate (M108 A2 — `docs/milestones/M108.md`):
//! "No setting has divergent defaults across components (lint check)."
//!
//! The daemon is the single owner of settings (`ConfigV2::default()` is the
//! source of truth, M14). Raycast, the extension and the app only render and
//! modify them (M108 T1). This gate cross-checks the preference defaults
//! declared in `packages/raycast/package.json` against the daemon's own
//! defaults, so a future change to either side cannot quietly reintroduce the
//! `autoDownloadZip` drift the milestone was opened on (Raycast `true` vs
//! daemon/extension `false`, `docs/milestones/M0.md` H-017).
//!
//! Run as `cargo run -p xtask -- divergent-defaults` and as a CI step
//! alongside `error-lint`, `codegen --check` and `registry --check`. The gate
//! is always a check (no write side); `--check` is accepted as a no-op alias
//! so the CI step can mirror the `codegen --check` spelling.
//!
//! # Why a dedicated gate
//!
//! The daemon default lives in Rust (`braid_model::config_v2::ConfigV2`),
//! the Raycast default lives in JSON (`packages/raycast/package.json`). No
//! type system spans the two, so drift is silent — exactly the failure mode
//! H-017 found. A textual diff is not enough either: the names differ
//! (`auto_download_zip` vs `autoDownloadZip`) and only a subset of Raycast
//! preferences have a daemon-owned counterpart. This module is the explicit
//! mapping table the roadmap demanded, enforced in CI.

use anyhow::{Context, Result, bail};
use braid_model::config_v2::ConfigV2;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// One default-divergence violation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Divergence {
    /// The Raycast preference name (`autoDownloadZip`).
    pub raycast_pref: String,
    /// The daemon-owned config path (`privacy.auto_download_zip`).
    pub daemon_path: String,
    /// The Raycast-declared default (rendered as the JSON literal).
    pub raycast_default: String,
    /// The daemon's `ConfigV2::default()` value (rendered as JSON).
    pub daemon_default: String,
}

/// Reads one daemon-owned default out of `ConfigV2` for cross-checking against
/// the Raycast preference of the same name.
type PrefReader = Box<dyn Fn(&ConfigV2) -> Value + Send + Sync>;

/// The canonical mapping between Raycast preference names and the
/// daemon-owned `ConfigV2` fields they proxy. Only preferences with a
/// daemon counterpart are checked — Raycast-local UX defaults (e.g.
/// `muteDurationMinutes`) have no daemon owner and are intentionally absent.
///
/// Each entry pairs the Raycast preference name with a closure that reads
/// the value out of `ConfigV2::default()`, so the lint never drifts from the
/// Rust default it is comparing against.
fn known_prefs() -> Vec<(&'static str, PrefReader)> {
    vec![
        (
            "autoDownloadZip",
            Box::new(|cfg: &ConfigV2| Value::Bool(cfg.privacy.auto_download_zip)),
        ),
        (
            "notifyWhenFocused",
            Box::new(|cfg: &ConfigV2| Value::Bool(cfg.notifications.notify_when_focused)),
        ),
        (
            "favoriteEditor",
            Box::new(|cfg: &ConfigV2| Value::String(cfg.editors.favorite.clone())),
        ),
    ]
}

/// Reads the Raycast preference defaults from `packages/raycast/package.json`,
/// returning a map of `name → default` for every preference that declares a
/// `default`. Preferences without a `default` key are Raycast-required and
/// have no default to diverge, so they are skipped.
fn raycast_defaults(root: &Path) -> Result<Vec<(String, Value)>> {
    let path = root.join("packages/raycast/package.json");
    let text =
        std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    let doc: Value =
        serde_json::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
    let prefs = doc
        .get("preferences")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            anyhow::anyhow!("packages/raycast/package.json has no `preferences` array")
        })?;
    let mut out = Vec::new();
    for pref in prefs {
        let Some(name) = pref.get("name").and_then(Value::as_str) else {
            continue;
        };
        // A preference with no `default` key is required (no default to check).
        if let Some(default) = pref.get("default") {
            out.push((name.to_string(), default.clone()));
        }
    }
    Ok(out)
}

/// Computes the divergences between the Raycast preference defaults and the
/// daemon's `ConfigV2::default()`, for the preferences in [`known_prefs`].
/// Pure function: the seeded-`defaults` form lets the unit tests exercise the
/// comparison without touching the filesystem.
pub fn divergences(raycast: &[(String, Value)], daemon: &ConfigV2) -> Vec<Divergence> {
    let mut out = Vec::new();
    for (pref, read) in known_prefs() {
        let Some((_, raycast_default)) = raycast.iter().find(|(name, _)| name == pref) else {
            // The preference was removed from Raycast — not a divergence,
            // and removing the mapping is a separate review concern.
            continue;
        };
        let daemon_default = read(daemon);
        if raycast_default != &daemon_default {
            out.push(Divergence {
                raycast_pref: pref.to_string(),
                daemon_path: daemon_path_for(pref),
                raycast_default: render(raycast_default),
                daemon_default: render(&daemon_default),
            });
        }
    }
    out
}

/// The human-readable daemon config path for a Raycast preference name.
fn daemon_path_for(pref: &str) -> String {
    match pref {
        "autoDownloadZip" => "privacy.auto_download_zip".to_string(),
        "notifyWhenFocused" => "notifications.notify_when_focused".to_string(),
        "favoriteEditor" => "editors.favorite".to_string(),
        other => other.to_string(),
    }
}

/// Renders a JSON value the way it appears in `package.json` (booleans as
/// `true`/`false`, strings quoted) so the violation message is copy-pasteable.
fn render(value: &Value) -> String {
    match value {
        Value::Bool(b) => b.to_string(),
        Value::String(s) => format!("\"{s}\""),
        other => other.to_string(),
    }
}

/// The M108 A2 gate over the real tree.
///
/// # Errors
///
/// Returns an error listing every divergence when the Raycast preference
/// defaults do not match the daemon's `ConfigV2::default()`.
pub fn run_divergent_defaults() -> Result<()> {
    let root = repo_root();
    let raycast = raycast_defaults(&root)?;
    let daemon = ConfigV2::default();
    let drift = divergences(&raycast, &daemon);
    if drift.is_empty() {
        println!(
            "divergent-defaults ok: {} Raycast preference default(s) match ConfigV2::default()",
            known_prefs().len()
        );
        return Ok(());
    }
    eprintln!(
        "divergent-defaults: {} divergence(s) (M108 A2 — daemon owns settings):",
        drift.len()
    );
    for d in &drift {
        eprintln!(
            "  packages/raycast/package.json `{}` = {} but ConfigV2::default() `{}` = {}",
            d.raycast_pref, d.raycast_default, d.daemon_path, d.daemon_default
        );
    }
    bail!("divergent preference defaults found");
}

/// Workspace root (shared shape with `main.rs` and `error_lint.rs`).
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::{divergences, known_prefs};
    use braid_model::config_v2::ConfigV2;
    use serde_json::json;

    /// M108 A2 — "No setting has divergent defaults across components (lint
    /// check)." This is the first failing test that drove the gate: a seeded
    /// `autoDownloadZip = true` Raycast default against the daemon's `false`
    /// is reported as exactly one divergence.
    #[test]
    fn a_seeded_divergence_is_reported() {
        let raycast = vec![
            ("autoDownloadZip".to_string(), json!(true)),
            ("notifyWhenFocused".to_string(), json!(false)),
            ("favoriteEditor".to_string(), json!("zed")),
        ];
        let drift = divergences(&raycast, &ConfigV2::default());
        assert_eq!(drift.len(), 1, "only autoDownloadZip diverges: {drift:?}");
        assert_eq!(drift[0].raycast_pref, "autoDownloadZip");
        assert_eq!(drift[0].daemon_path, "privacy.auto_download_zip");
        assert_eq!(drift[0].raycast_default, "true");
        assert_eq!(drift[0].daemon_default, "false");
    }

    /// M108 A2 (the green side): when every Raycast default matches the
    /// daemon default, the gate reports zero divergences.
    #[test]
    fn matched_defaults_report_no_divergence() {
        let raycast = vec![
            ("autoDownloadZip".to_string(), json!(false)),
            ("notifyWhenFocused".to_string(), json!(false)),
            ("favoriteEditor".to_string(), json!("zed")),
        ];
        let drift = divergences(&raycast, &ConfigV2::default());
        assert!(drift.is_empty(), "no divergence expected: {drift:?}");
    }

    /// The favorite-editor default is part of the gate: a Raycast-side change
    /// to `cursor` against the daemon's `zed` is flagged, so the mapping
    /// table cannot rot silently.
    #[test]
    fn favorite_editor_divergence_is_reported() {
        let raycast = vec![
            ("autoDownloadZip".to_string(), json!(false)),
            ("notifyWhenFocused".to_string(), json!(false)),
            ("favoriteEditor".to_string(), json!("cursor")),
        ];
        let drift = divergences(&raycast, &ConfigV2::default());
        assert_eq!(drift.len(), 1, "{drift:?}");
        assert_eq!(drift[0].raycast_pref, "favoriteEditor");
    }

    /// Preferences Raycast declares but the daemon does not own (e.g.
    /// `muteDurationMinutes`) are not divergences — they have no daemon
    /// counterpart to drift from.
    #[test]
    fn raycast_only_prefs_are_not_divergences() {
        let raycast = vec![
            ("autoDownloadZip".to_string(), json!(false)),
            ("notifyWhenFocused".to_string(), json!(false)),
            ("favoriteEditor".to_string(), json!("zed")),
            ("muteDurationMinutes".to_string(), json!("30")),
        ];
        let drift = divergences(&raycast, &ConfigV2::default());
        assert!(drift.is_empty(), "{drift:?}");
    }

    /// The mapping table covers the three M108 preferences the milestone
    /// names; a future edit that drops one is caught here.
    #[test]
    fn known_prefs_covers_the_m108_set() {
        let names: Vec<&str> = known_prefs().iter().map(|(name, _)| *name).collect();
        assert_eq!(
            names,
            vec!["autoDownloadZip", "notifyWhenFocused", "favoriteEditor"]
        );
    }
}
