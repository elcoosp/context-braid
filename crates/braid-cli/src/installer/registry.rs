//! M20 T2 — the native-messaging browser registry and the extension
//! approval ledger.
//!
//! Two changes the milestone pins:
//!
//! 1. Manifests are generated **from a registry** (every Chromium fork and
//!    Firefox variant `ContextBraid` supports; the `LaunchServices` detection of
//!    *installed* browsers is M47 T1 and deliberately out of scope here —
//!    installing for a browser that is not installed is harmless: the
//!    manifest simply waits for it).
//! 2. `allowed_origins` come from the **approval ledger** — the shipped
//!    store IDs plus IDs the user explicitly approved — and every ID is
//!    validated against Chromium's `^[a-p]{32}$` shape. Origins found in
//!    pre-existing manifests are migrated once (H-011 lineage: a
//!    re-install must not silently drop a previously approved ID), but
//!    entries that fail validation are dropped, not propagated.

use crate::installer::layout::InstallLayout;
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

/// One browser target of the registry (M20 T2, list per M47).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrowserTarget {
    /// Human-readable browser name (diagnostics).
    pub name: &'static str,
    /// Manifest directory relative to the application-support root.
    pub manifest_dir: &'static str,
    /// The manifest family.
    pub family: BrowserFamily,
}

/// The registry table, kept as a module-level const so the accessor stays
/// a one-liner (`clippy::too_many_lines`).
const BROWSERS: [BrowserTarget; 20] = [
    BrowserTarget {
        name: "Chrome",
        manifest_dir: "Google/Chrome/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
    },
    BrowserTarget {
        name: "Chrome Beta",
        manifest_dir: "Google/Chrome Beta/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
    },
    BrowserTarget {
        name: "Chrome Dev",
        manifest_dir: "Google/Chrome Dev/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
    },
    BrowserTarget {
        name: "Chrome Canary",
        manifest_dir: "Google/Chrome Canary/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
    },
    BrowserTarget {
        name: "Chromium",
        manifest_dir: "Chromium/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
    },
    BrowserTarget {
        name: "Brave",
        manifest_dir: "BraveSoftware/Brave-Browser/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
    },
    BrowserTarget {
        name: "Brave Beta",
        manifest_dir: "BraveSoftware/Brave-Browser-Beta/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
    },
    BrowserTarget {
        name: "Brave Dev",
        manifest_dir: "BraveSoftware/Brave-Browser-Dev/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
    },
    BrowserTarget {
        name: "Brave Nightly",
        manifest_dir: "BraveSoftware/Brave-Browser-Nightly/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
    },
    BrowserTarget {
        name: "Edge",
        manifest_dir: "Microsoft Edge/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
    },
    BrowserTarget {
        name: "Edge Beta",
        manifest_dir: "Microsoft Edge Beta/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
    },
    BrowserTarget {
        name: "Edge Dev",
        manifest_dir: "Microsoft Edge Dev/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
    },
    BrowserTarget {
        name: "Edge Canary",
        manifest_dir: "Microsoft Edge Canary/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
    },
    BrowserTarget {
        name: "Vivaldi",
        manifest_dir: "Vivaldi/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
    },
    BrowserTarget {
        name: "Arc",
        manifest_dir: "Arc/User Data/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
    },
    BrowserTarget {
        name: "Opera",
        manifest_dir: "Opera Software/Opera Stable/NativeMessagingHosts",
        family: BrowserFamily::Chromium,
    },
    BrowserTarget {
        name: "Firefox (and ESR/Dev/Nightly)",
        manifest_dir: "Mozilla/NativeMessagingHosts",
        family: BrowserFamily::Firefox,
    },
    BrowserTarget {
        name: "LibreWolf",
        manifest_dir: "LibreWolf/NativeMessagingHosts",
        family: BrowserFamily::Firefox,
    },
    BrowserTarget {
        name: "Waterfox",
        manifest_dir: "Waterfox/NativeMessagingHosts",
        family: BrowserFamily::Firefox,
    },
    BrowserTarget {
        name: "Zen",
        manifest_dir: "Zen/NativeMessagingHosts",
        family: BrowserFamily::Firefox,
    },
];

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

/// The ledger of approved Chromium extension IDs (M20 T2).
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

    /// Migrates valid origins from pre-existing manifests into the ledger
    /// (H-011 lineage: previously approved IDs survive a reinstall). The
    /// manifests are read from the application-support root using the
    /// registry table.
    pub fn migrate_from_existing_manifests(&mut self, app_support: &Path) {
        for target in browser_registry() {
            if target.family != BrowserFamily::Chromium {
                continue;
            }
            let manifest = app_support.join(target.manifest_dir).join(NM_MANIFEST_FILE);
            let Ok(raw) = fs::read_to_string(&manifest) else {
                continue;
            };
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) else {
                continue;
            };
            if let Some(list) = value.get("allowed_origins").and_then(|v| v.as_array()) {
                for item in list {
                    let Some(origin) = item.as_str() else {
                        continue;
                    };
                    if let Some(id) = origin
                        .strip_prefix("chrome-extension://")
                        .and_then(|rest| rest.strip_suffix('/'))
                        && is_valid_extension_id(id)
                    {
                        self.ids.insert(id.to_string());
                    }
                }
            }
        }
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

/// Writes the native-messaging manifests for every registry target from the
/// ledger (M20 T2). Returns the written paths.
///
/// # Errors
///
/// Returns an error when a manifest cannot be serialized or written.
pub fn write_native_messaging_manifests(
    app_support: &Path,
    host_link: &Path,
    ledger: &ApprovalLedger,
) -> Result<Vec<PathBuf>> {
    let mut written = Vec::new();
    for target in browser_registry() {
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

/// Removes our manifest from every registry target (M20 T4). Returns the
/// removed paths.
///
/// # Errors
///
/// Returns an error when a manifest file exists but cannot be removed.
pub fn remove_native_messaging_manifests(layout: &InstallLayout) -> Result<Vec<PathBuf>> {
    let mut removed = Vec::new();
    for target in browser_registry() {
        let manifest = layout
            .app_support
            .join(target.manifest_dir)
            .join(NM_MANIFEST_FILE);
        if manifest.exists() {
            fs::remove_file(&manifest)
                .with_context(|| format!("removing {}", manifest.display()))?;
            removed.push(manifest);
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::{
        ApprovalLedger, BrowserFamily, NM_MANIFEST_FILE, browser_registry,
        remove_native_messaging_manifests, write_native_messaging_manifests,
    };
    use crate::installer::layout::InstallLayout;
    use anyhow::Result;
    use std::fs;

    fn scratch(tag: &str) -> Result<tempfile::TempDir> {
        tempfile::Builder::new()
            .prefix(&format!("braid-m20-reg-{tag}-"))
            .tempdir()
            .map_err(Into::into)
    }

    /// M0 H-011 lineage, still true under the M20 ledger: pre-existing
    /// user-approved origins survive regeneration.
    #[test]
    fn manifests_are_generated_with_merged_origins() -> Result<()> {
        let dir = scratch("gen")?;
        let app_support = dir.path().join("Library/Application Support");
        let host_link = app_support.join("ContextBraid/bin/braid");
        let existing_dir = app_support.join("Google/Chrome/NativeMessagingHosts");
        fs::create_dir_all(&existing_dir)?;
        fs::write(
            existing_dir.join(NM_MANIFEST_FILE),
            r#"{"allowed_origins":["chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaab/"]}"#,
        )?;

        let mut ledger = ApprovalLedger::shipped_only();
        ledger.migrate_from_existing_manifests(&app_support);
        ledger.approve(["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaac"])?;
        ledger.save(&app_support.join("ContextBraid/approved-extensions.json"))?;
        write_native_messaging_manifests(&app_support, &host_link, &ledger)?;

        let chromium = fs::read_to_string(existing_dir.join(NM_MANIFEST_FILE))?;
        let value: serde_json::Value = serde_json::from_str(&chromium)?;
        assert_eq!(value["name"], "com.contextbraid.host");
        assert_eq!(value["type"], "stdio");
        assert_eq!(
            value["path"].as_str(),
            Some(host_link.to_string_lossy().as_ref()),
            "the manifest points at the shipped host link"
        );
        let origins: Vec<String> = value["allowed_origins"]
            .as_array()
            .map_or_else(Vec::new, |a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            });
        assert!(
            origins.contains(&"chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaab/".to_string()),
            "pre-existing user-approved origin survives: {origins:?}"
        );
        assert!(
            origins.contains(&"chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaac/".to_string()),
            "explicitly approved id is added: {origins:?}"
        );
        assert!(
            origins.contains(&"chrome-extension://dglmcdpnglffnfdnhaeaifholhncglgc/".to_string()),
            "the shipped extension id is always included: {origins:?}"
        );

        let firefox = fs::read_to_string(
            app_support.join("Mozilla/NativeMessagingHosts/com.contextbraid.host.json"),
        )?;
        let ff: serde_json::Value = serde_json::from_str(&firefox)?;
        assert_eq!(
            ff["allowed_extensions"][0], "contextbraid@extensions.local",
            "Firefox manifest gates on the add-on id"
        );
        Ok(())
    }

    /// M20 T2: the registry covers both families and every entry's
    /// manifest dir ends in `NativeMessagingHosts`.
    #[test]
    fn registry_is_well_formed_and_deduplicated() {
        let mut seen = std::collections::BTreeSet::new();
        for target in browser_registry() {
            assert!(target.manifest_dir.ends_with("NativeMessagingHosts"));
            assert_ne!(target.name, "");
            assert!(seen.insert(target.manifest_dir), "duplicate {target:?}");
        }
        assert!(browser_registry().len() >= 16);
        assert!(
            browser_registry()
                .iter()
                .any(|t| t.family == BrowserFamily::Firefox)
        );
    }

    /// M20 T2: ledger persistence is deterministic and load/approve is
    /// validated.
    #[test]
    fn ledger_round_trips_and_validates() -> Result<()> {
        let dir = scratch("ledger")?;
        let path = dir.path().join("approved-extensions.json");
        let mut ledger = ApprovalLedger::shipped_only();
        ledger.approve(["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaad"])?;
        ledger.save(&path)?;
        let raw = fs::read_to_string(&path)?;
        let mut ledger_again = ApprovalLedger::shipped_only();
        ledger_again.approve(["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaad"])?;
        ledger_again.save(&path)?;
        assert_eq!(
            raw,
            fs::read_to_string(&path)?,
            "ledger serialization is deterministic"
        );
        let loaded = ApprovalLedger::load(&path);
        assert_eq!(loaded, ledger_again);
        assert!(
            ledger
                .chromium_origins()
                .contains(&"chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaad/".to_string())
        );

        let mut bad = ApprovalLedger::shipped_only();
        assert!(bad.approve(["nope"]).is_err());
        assert!(bad.approve([""]).is_ok(), "empty input approves nothing");
        // A corrupt ledger file degrades to shipped-only instead of failing.
        fs::write(&path, "not json at all")?;
        assert_eq!(ApprovalLedger::load(&path), ApprovalLedger::shipped_only());
        Ok(())
    }

    /// M20 T4: manifest removal reports exactly what it removed.
    #[test]
    fn manifest_removal_is_reported() -> Result<()> {
        let dir = scratch("rm")?;
        let home = dir.path().to_path_buf();
        let layout = InstallLayout::for_roots(
            home.clone(),
            home.join("Library/Application Support"),
            home.join("Library/Caches"),
            home.join("Library/Logs"),
        );
        let ledger = ApprovalLedger::shipped_only();
        ledger.save(&layout.ledger_path())?;
        write_native_messaging_manifests(&layout.app_support, &layout.host_link(), &ledger)?;
        let removed = remove_native_messaging_manifests(&layout)?;
        assert_eq!(removed.len(), browser_registry().len());
        assert_eq!(remove_native_messaging_manifests(&layout)?.len(), 0);
        Ok(())
    }
}
