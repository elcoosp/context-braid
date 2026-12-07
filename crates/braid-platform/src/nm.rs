//! The native-messaging manifest registry (M47, `docs/milestones/M47.md`):
//! one registry-driven table of every supported browser variant, the
//! approval ledger, and the manifest lifecycle shared by the installer
//! (`braid-cli`) and the doctor (`braid-daemon`).
//!
//! M47 pins three contracts:
//!
//! 1. **T1** — the directory table carries the `LaunchServices` bundle ids of
//!    its browser, so the installer registers the native host for the
//!    browsers actually present and the doctor scopes its verification the
//!    same way. A target without a verified bundle id (e.g. Zen) cannot be
//!    detected, so it always registers — the manifest simply waits for it.
//! 2. **T2** — `allowed_origins` come from explicit user pairing (the
//!    persisted approval ledger) plus the published store IDs. The implicit
//!    merge of pre-existing manifest origins (trust-on-first-use, M20) is
//!    removed: manifest content is never trusted as approval evidence.
//! 3. **T3** — the doctor verifies every installed browser's manifest
//!    points at the current host link and can repair a stale or missing one
//!    (`doctor --fix`, A2: "a manifest pointing at a deleted binary is
//!    detected and repaired").

use crate::traits::AppInstallationProbe;
use anyhow::{Context, Result};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// The published store extension IDs (M47 T2: "explicit user pairing plus
/// the published store IDs").
pub const SHIPPED_EXTENSION_IDS: [&str; 1] = ["dglmcdpnglffnfdnhaeaifholhncglgc"];

/// The add-on ID the Firefox-family manifests allow.
pub const FIREFOX_ADDON_ID: &str = "contextbraid@extensions.local";

/// The native-messaging host name shared by every manifest.
pub const NM_HOST_NAME: &str = "com.contextbraid.host";

/// The manifest file name inside each browser's `NativeMessagingHosts` dir.
pub const NM_MANIFEST_FILE: &str = "com.contextbraid.host.json";

/// The manifest family a browser target speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserFamily {
    /// Chromium-family: `allowed_origins` gate on the extension ID.
    Chromium,
    /// Firefox-family: `allowed_extensions` gate on the add-on ID.
    Firefox,
}

/// One browser target of the registry (M20 T2 table, detection per M47 T1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrowserTarget {
    /// Human-readable browser name (diagnostics).
    pub name: &'static str,
    /// Manifest directory relative to the application-support root.
    pub manifest_dir: &'static str,
    /// The manifest family.
    pub family: BrowserFamily,
    /// The macOS bundle ids that identify this target (`LaunchServices`
    /// detection, M47 T1). Several ids when one manifest directory serves
    /// several Firefox channels. Empty when no bundle id is verified yet —
    /// the target is then treated as always installed (cannot be detected).
    pub bundle_ids: &'static [&'static str],
}

/// The registry table, kept as a module-level const so the accessor stays
/// a one-liner (`clippy::too_many_lines`). Manifest directories follow the
/// M20 table; bundle ids mirror `registry/browsers.yaml` (M35/M46) —
/// channels carry theirs only when macOS can distinguish them, and a
/// target without a verified id (Zen) always registers (undetectable ⇒ the
/// manifest waits).
const BROWSERS: [BrowserTarget; 20] = [
    BrowserTarget {
        name: "Chrome",
        manifest_dir: "Google/Chrome/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
        bundle_ids: &["com.google.Chrome"],
    },
    BrowserTarget {
        name: "Chrome Beta",
        manifest_dir: "Google/Chrome Beta/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
        bundle_ids: &["com.google.Chrome.beta"],
    },
    BrowserTarget {
        name: "Chrome Dev",
        manifest_dir: "Google/Chrome Dev/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
        bundle_ids: &["com.google.Chrome.dev"],
    },
    BrowserTarget {
        name: "Chrome Canary",
        manifest_dir: "Google/Chrome Canary/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
        bundle_ids: &["com.google.Chrome.canary"],
    },
    BrowserTarget {
        name: "Chromium",
        manifest_dir: "Chromium/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
        bundle_ids: &["org.chromium.Chromium"],
    },
    BrowserTarget {
        name: "Brave",
        manifest_dir: "BraveSoftware/Brave-Browser/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
        bundle_ids: &["com.brave.Browser"],
    },
    BrowserTarget {
        name: "Brave Beta",
        manifest_dir: "BraveSoftware/Brave-Browser-Beta/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
        bundle_ids: &["com.brave.Browser.beta"],
    },
    BrowserTarget {
        name: "Brave Dev",
        manifest_dir: "BraveSoftware/Brave-Browser-Dev/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
        bundle_ids: &["com.brave.Browser.dev"],
    },
    BrowserTarget {
        name: "Brave Nightly",
        manifest_dir: "BraveSoftware/Brave-Browser-Nightly/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
        bundle_ids: &["com.brave.Browser.nightly"],
    },
    BrowserTarget {
        name: "Edge",
        manifest_dir: "Microsoft Edge/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
        bundle_ids: &["com.microsoft.edgemac"],
    },
    BrowserTarget {
        name: "Edge Beta",
        manifest_dir: "Microsoft Edge Beta/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
        bundle_ids: &["com.microsoft.edgemac.Beta"],
    },
    BrowserTarget {
        name: "Edge Dev",
        manifest_dir: "Microsoft Edge Dev/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
        bundle_ids: &["com.microsoft.edgemac.Dev"],
    },
    BrowserTarget {
        name: "Edge Canary",
        manifest_dir: "Microsoft Edge Canary/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
        bundle_ids: &["com.microsoft.edgemac.Canary"],
    },
    BrowserTarget {
        name: "Vivaldi",
        manifest_dir: "Vivaldi/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
        bundle_ids: &["com.vivaldi.Vivaldi"],
    },
    BrowserTarget {
        name: "Arc",
        manifest_dir: "Arc/User Data/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
        bundle_ids: &["company.thebrowser.Browser"],
    },
    BrowserTarget {
        name: "Opera",
        manifest_dir: "Opera Software/Opera Stable/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
        bundle_ids: &["com.operasoftware.Opera"],
    },
    BrowserTarget {
        name: "Firefox (and ESR/Dev/Nightly)",
        manifest_dir: "Mozilla/NativeMessagingHosts",
        family: BrowserFamily::Firefox,
        bundle_ids: &[
            "org.mozilla.firefox",
            "org.mozilla.firefoxdeveloperedition",
            "org.mozilla.nightly",
        ],
    },
    BrowserTarget {
        name: "LibreWolf",
        manifest_dir: "LibreWolf/NativeMessagingHosts",
        family: BrowserFamily::Firefox,
        bundle_ids: &["io.gitlab.librewolf-community"],
    },
    BrowserTarget {
        name: "Waterfox",
        manifest_dir: "Waterfox/NativeMessagingHosts",
        family: BrowserFamily::Firefox,
        bundle_ids: &["net.waterfox.current"],
    },
    BrowserTarget {
        name: "Zen",
        manifest_dir: "Zen/NativeMessagingHosts",
        family: BrowserFamily::Firefox,
        // Bundle id pending verification (registry/browsers.yaml): the
        // target cannot be detected, so its manifest always registers.
        bundle_ids: &[],
    },
];

/// The registry of every supported browser target, in manifest order.
#[must_use]
pub fn browser_registry() -> &'static [BrowserTarget] {
    &BROWSERS
}

/// Chromium extension IDs are 32 characters from `a` to `p`
/// (M20 T2: validate `^[a-p]{32}$` without pulling in a regex).
#[must_use]
pub fn is_valid_extension_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() && (b'a'..=b'p').contains(&b))
}

/// `<app_support>/ContextBraid` — the installation base directory.
#[must_use]
pub fn base_dir(app_support: &Path) -> PathBuf {
    app_support.join("ContextBraid")
}

/// The `braid-host` link the native-messaging manifests point at.
#[must_use]
pub fn host_link(app_support: &Path) -> PathBuf {
    base_dir(app_support).join("bin/braid-host")
}

/// The extension-approval ledger path.
#[must_use]
pub fn ledger_path(app_support: &Path) -> PathBuf {
    base_dir(app_support).join("approved-extensions.json")
}

/// The application-support root for `home`, mirroring
/// `InstallLayout::detect` (`dirs::data_local_dir`): `~/Library/Application
/// Support` on macOS, `~/.local/share` under the default XDG layout.
/// Derived from the injected `home` so the doctor stays deterministic under
/// test (INV-01: no process-environment reads inside checks).
#[must_use]
pub fn app_support_root(home: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        home.join("Library/Application Support")
    }
    #[cfg(not(target_os = "macos"))]
    {
        home.join(".local/share")
    }
}

/// The registry targets whose browser is installed per `probe` (M47 T1).
/// Targets without a verified bundle id always count as installed (the
/// manifest waits for the browser). Order follows the registry.
#[must_use]
pub fn installed_targets(probe: &dyn AppInstallationProbe) -> Vec<&'static BrowserTarget> {
    browser_registry()
        .iter()
        .filter(|target| target_is_installed(target, probe))
        .collect()
}

/// The registry targets the probe *positively* detects (M47 T3): only
/// targets with verified bundle ids can be verified by the doctor — an
/// undetectable target (no bundle id yet) is excluded rather than guessed
/// at (INV-15: honest state). Order follows the registry.
#[must_use]
pub fn detected_targets(probe: &dyn AppInstallationProbe) -> Vec<&'static BrowserTarget> {
    browser_registry()
        .iter()
        .filter(|target| !target.bundle_ids.is_empty() && target_is_installed(target, probe))
        .collect()
}

fn target_is_installed(target: &BrowserTarget, probe: &dyn AppInstallationProbe) -> bool {
    target.bundle_ids.is_empty() || !probe.installed_apps(target.bundle_ids).is_empty()
}

/// The ledger of approved Chromium extension IDs (M20 T2 table, M47 T2
/// semantics: explicit pairing only).
///
/// Backed by `<base>/approved-extensions.json`; a missing or unreadable
/// ledger degrades to the shipped store IDs (never to an empty set, so a
/// corrupted file cannot break native messaging).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalLedger {
    ids: BTreeSet<String>,
}

impl ApprovalLedger {
    /// The ledger with only the shipped store IDs approved.
    #[must_use]
    pub fn shipped_only() -> Self {
        Self {
            ids: SHIPPED_EXTENSION_IDS
                .iter()
                .map(|id| (*id).to_string())
                .collect(),
        }
    }

    /// Loads the ledger, falling back to [`ApprovalLedger::shipped_only`].
    #[must_use]
    pub fn load(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::shipped_only();
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) else {
            return Self::shipped_only();
        };
        let mut ids = Self::shipped_only().ids;
        if let Some(list) = value
            .get("approved_extension_ids")
            .and_then(|v| v.as_array())
        {
            for item in list {
                if let Some(id) = item.as_str()
                    && is_valid_extension_id(id)
                {
                    ids.insert(id.to_string());
                }
            }
        }
        Self { ids }
    }

    /// Persists the ledger deterministically (sorted keys and values).
    ///
    /// # Errors
    ///
    /// Returns an error when the file cannot be written.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        }
        let value = serde_json::json!({
            "approved_extension_ids": self.ids.iter().collect::<Vec<_>>(),
            "allowed_origins": self.chromium_origins(),
        });
        fs::write(path, serde_json::to_string_pretty(&value)?)
            .with_context(|| format!("writing {}", path.display()))?;
        Ok(())
    }

    /// Approves IDs after validation (M20 T2: only valid, explicitly
    /// approved IDs are ever written to manifests).
    ///
    /// # Errors
    ///
    /// Returns an error listing every invalid ID; nothing is approved in
    /// that case.
    pub fn approve<I, S>(&mut self, ids: I) -> Result<()>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut invalid = Vec::new();
        let mut valid = Vec::new();
        for id in ids {
            let id = id.as_ref().trim();
            if is_valid_extension_id(id) {
                valid.push(id.to_string());
            } else if !id.is_empty() {
                invalid.push(id.to_string());
            }
        }
        if !invalid.is_empty() {
            return Err(anyhow::anyhow!(
                "invalid extension ID(s) (expected ^[a-p]{{32}}$): {}",
                invalid.join(", ")
            ));
        }
        self.ids.extend(valid);
        Ok(())
    }

    /// The approved IDs (sorted).
    #[must_use]
    pub fn ids(&self) -> Vec<String> {
        self.ids.iter().cloned().collect()
    }

    /// The Chromium `allowed_origins` the manifests must carry (sorted).
    #[must_use]
    pub fn chromium_origins(&self) -> Vec<String> {
        self.ids
            .iter()
            .map(|id| format!("chrome-extension://{id}/"))
            .collect()
    }
}

/// Writes the native-messaging manifests for `targets` from the ledger
/// (M47 T1: the caller scopes the target list to the detected browsers).
/// Returns the written paths.
///
/// # Errors
///
/// Returns an error when a manifest cannot be serialized or written.
pub fn write_native_messaging_manifests_for(
    app_support: &Path,
    host_link: &Path,
    ledger: &ApprovalLedger,
    targets: &[&BrowserTarget],
) -> Result<Vec<PathBuf>> {
    let mut written = Vec::new();
    for target in targets {
        let dir = app_support.join(target.manifest_dir);
        fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let manifest = match target.family {
            BrowserFamily::Chromium => serde_json::json!({
                "name": NM_HOST_NAME,
                "description": "ContextBraid Native Messaging Host",
                "path": host_link,
                "type": "stdio",
                "allowed_origins": ledger.chromium_origins(),
            }),
            BrowserFamily::Firefox => serde_json::json!({
                "name": NM_HOST_NAME,
                "description": "ContextBraid Native Messaging Host",
                "path": host_link,
                "type": "stdio",
                "allowed_extensions": [FIREFOX_ADDON_ID],
            }),
        };
        let path = dir.join(NM_MANIFEST_FILE);
        fs::write(&path, serde_json::to_string_pretty(&manifest)?)
            .with_context(|| format!("writing {}", path.display()))?;
        written.push(path);
    }
    Ok(written)
}

/// Writes the native-messaging manifests for every registry target.
///
/// # Errors
///
/// Returns an error when a manifest cannot be serialized or written.
pub fn write_native_messaging_manifests(
    app_support: &Path,
    host_link: &Path,
    ledger: &ApprovalLedger,
) -> Result<Vec<PathBuf>> {
    let targets: Vec<&BrowserTarget> = browser_registry().iter().collect();
    write_native_messaging_manifests_for(app_support, host_link, ledger, &targets)
}

/// Removes our manifest from every registry target (M20 T4). Returns the
/// removed paths.
///
/// # Errors
///
/// Returns an error when a manifest file exists but cannot be removed.
pub fn remove_native_messaging_manifests(app_support: &Path) -> Result<Vec<PathBuf>> {
    let mut removed = Vec::new();
    for target in browser_registry() {
        let manifest = app_support.join(target.manifest_dir).join(NM_MANIFEST_FILE);
        if manifest.exists() {
            fs::remove_file(&manifest)
                .with_context(|| format!("removing {}", manifest.display()))?;
            removed.push(manifest);
        }
    }
    Ok(removed)
}

/// One manifest audit finding (M47 T3): what the doctor saw for one
/// installed browser target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestAudit {
    /// The registry target name (e.g. `"Arc"`).
    pub target: &'static str,
    /// The manifest path under the application-support root.
    pub manifest: PathBuf,
    /// `None` when the manifest is correct; the problem otherwise.
    pub problem: Option<ManifestProblem>,
}

/// A manifest problem the doctor reports (M47 T3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestProblem {
    /// No manifest for an installed browser.
    Missing,
    /// The manifest is not parseable JSON or carries the wrong host name.
    Malformed,
    /// The manifest's `path` is not the current host link (A2: the
    /// classic case is a deleted or moved binary).
    StaleBinary {
        /// The path recorded in the manifest.
        found: String,
    },
}

/// Audits the manifests of `targets` against `expected_host` (M47 T3).
/// Findings are returned in registry order; a correct manifest produces an
/// entry with `problem: None` so callers can report coverage honestly.
#[must_use]
pub fn audit_manifests(
    app_support: &Path,
    expected_host: &Path,
    targets: &[&BrowserTarget],
) -> Vec<ManifestAudit> {
    let expected = expected_host.to_string_lossy();
    targets
        .iter()
        .map(|target| {
            let manifest = app_support.join(target.manifest_dir).join(NM_MANIFEST_FILE);
            let problem = audit_one(&manifest, &expected);
            ManifestAudit {
                target: target.name,
                manifest,
                problem,
            }
        })
        .collect()
}

/// The problem with one manifest file, or `None` when it is correct.
fn audit_one(manifest: &Path, expected_host: &str) -> Option<ManifestProblem> {
    let Ok(raw) = fs::read_to_string(manifest) else {
        return Some(ManifestProblem::Missing);
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Some(ManifestProblem::Malformed);
    };
    if value.get("name").and_then(|v| v.as_str()) != Some(NM_HOST_NAME) {
        return Some(ManifestProblem::Malformed);
    }
    match value.get("path").and_then(|v| v.as_str()) {
        // The path is compared textually: the writer stores the absolute
        // link path, so anything else (including a moved or deleted
        // binary) is stale (M47 A2).
        Some(found) if found == expected_host => None,
        Some(found) => Some(ManifestProblem::StaleBinary {
            found: found.to_string(),
        }),
        None => Some(ManifestProblem::Malformed),
    }
}
