//! The version-parity gate (M31 A2 — `docs/milestones/M31.md`):
//! "CI fails if component versions diverge from the release PR."
//!
//! Complements `scripts/sync-version.mjs` (the writer, `--set`): this is the
//! typed, extensible read-side parity gate. Each component version source is
//! a [`VersionSource`] impl; the [`VersionChecker`] reads them all and fails
//! CI when any source disagrees with the Cargo workspace version — the value
//! the release PR sets and `sync-version.mjs` propagates to every manifest.
//!
//! Runs as `cargo run -p xtask -- version-check` and as a CI step alongside
//! `docs-lint`, `error-lint`, `codegen --check`, `registry --check`,
//! `divergent-defaults` and `ci-pin`. The gate is always a check (no write
//! side); `--check` is a no-op alias so the CI step mirrors the
//! `codegen --check` spelling.
//!
//! # Why a typed gate alongside the TS sync
//!
//! `sync-version.mjs` writes (`--set`) and checks (`--check`) by regex over a
//! fixed file list. That catches a drifted manifest, but it cannot grow
//! typed: a new component (a `Swift` package, a `Homebrew` formula) is another
//! regex string, not a [`VersionSource`] impl with its own tests. The Rust
//! gate is the seam M31 T2 asks for — every version-bearing artifact is one
//! impl, the consensus rule is one function, and the release train's
//! compatibility promise (M31 T2: CLI/protocol `SemVer`, config migration
//! window) is enforced by the same gate that blocks a divergent PR.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

use crate::docs_lint::extract_workspace_version;

/// One version divergence: a source whose version disagrees with the Cargo
/// workspace version (the value the release PR sets).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Divergence {
    /// Source id (the [`VersionSource::name`]).
    pub source: &'static str,
    /// Repo-relative file path.
    pub file: String,
    /// The version the source actually carried.
    pub found: String,
    /// The Cargo workspace version every source must match.
    pub expected: String,
}

/// One live-readable version source. The release train's compatibility
/// promise (M31 T2) is enforced by the union of impls: a new version-bearing
/// artifact lands as one impl, not a scattered edit to a regex list.
pub trait VersionSource {
    /// Stable source id surfaced in [`Divergence::source`].
    fn name(&self) -> &'static str;
    /// Repo-relative file the source reads.
    fn file(&self) -> &'static str;
    /// The version the source carries, read live from `root`.
    ///
    /// # Errors
    ///
    /// Returns an error when the file is absent or malformed (a missing
    /// source is a hard failure, not a silent divergence).
    fn version(&self, root: &Path) -> Result<String>;
}

/// `[workspace.package].version` in `Cargo.toml` — the canonical value the
/// release PR sets and every other source must match.
pub struct CargoWorkspaceSource;

impl VersionSource for CargoWorkspaceSource {
    fn name(&self) -> &'static str {
        "cargo-workspace"
    }
    fn file(&self) -> &'static str {
        "Cargo.toml"
    }
    fn version(&self, root: &Path) -> Result<String> {
        let cargo = std::fs::read_to_string(root.join("Cargo.toml"))
            .with_context(|| "reading Cargo.toml for the workspace version")?;
        extract_workspace_version(&cargo)
            .with_context(|| "Cargo.toml has no [workspace.package].version")
    }
}

/// The `version` field of a JSON manifest (a `package.json`). Constructed
/// with the repo-relative path so the same impl covers the root package and
/// every workspace package.
pub struct PackageJsonSource {
    /// Repo-relative path to the `package.json`.
    pub rel: &'static str,
}

impl VersionSource for PackageJsonSource {
    fn name(&self) -> &'static str {
        "package-json"
    }
    fn file(&self) -> &'static str {
        self.rel
    }
    fn version(&self, root: &Path) -> Result<String> {
        let raw = std::fs::read_to_string(root.join(self.rel))
            .with_context(|| format!("reading {}", self.rel))?;
        let value: serde_json::Value =
            serde_json::from_str(&raw).with_context(|| format!("parsing {} as JSON", self.rel))?;
        value
            .get("version")
            .and_then(|v| v.as_str())
            .map(String::from)
            .with_context(|| format!("{} has no string `version` field", self.rel))
    }
}

/// The extension version embedded in the `store-listing.yml` zip names
/// (`context-braidextension-<version>-chrome.zip`). Parsed manually (no regex
/// dep): the zip-name token runs to the next whitespace and ends in `.zip`;
/// the version is everything after the `context-braidextension-` prefix up to
/// the *last* dash of the token — the trailing segment is the product
/// (`chrome`, `firefox`, `sources`). Reading to the *first* dash would
/// truncate a pre-release version (`0.5.0-beta.1` → `0.5.0`, the M32 T3
/// release train found exactly that when the beta bumped the workspace).
pub struct StoreListingSource;

impl VersionSource for StoreListingSource {
    fn name(&self) -> &'static str {
        "store-listing"
    }
    fn file(&self) -> &'static str {
        "store-listing.yml"
    }
    fn version(&self, root: &Path) -> Result<String> {
        let raw = std::fs::read_to_string(root.join("store-listing.yml"))
            .with_context(|| "reading store-listing.yml")?;
        let prefix = "context-braidextension-";
        let start = raw
            .find(prefix)
            .with_context(|| "store-listing.yml has no context-braidextension- zip name")?
            + prefix.len();
        let rest = &raw[start..];
        let token_end = rest.find(|c: char| c.is_whitespace()).unwrap_or(rest.len());
        let token = rest[..token_end]
            .strip_suffix(".zip")
            .with_context(|| "store-listing.yml zip name does not end in .zip")?;
        let version_end = token.rfind('-').with_context(
            || "store-listing.yml zip name has no product suffix after the version",
        )?;
        Ok(token[..version_end].to_string())
    }
}

/// The `CFBundleShortVersionString` entry in an Xcode `Info.plist`. Built
/// with the repo-relative path so the app, widgets, quick-look extension and
/// Safari containers each contribute one source.
pub struct XcodePlistSource {
    /// Repo-relative path to the `Info.plist`.
    pub rel: &'static str,
}

impl VersionSource for XcodePlistSource {
    fn name(&self) -> &'static str {
        "xcode-plist"
    }
    fn file(&self) -> &'static str {
        self.rel
    }
    fn version(&self, root: &Path) -> Result<String> {
        let raw = std::fs::read_to_string(root.join(self.rel))
            .with_context(|| format!("reading {}", self.rel))?;
        let key = "<key>CFBundleShortVersionString</key>";
        let key_at = raw
            .find(key)
            .with_context(|| format!("{} has no CFBundleShortVersionString key", self.rel))?;
        let rest = &raw[key_at + key.len()..];
        let open = rest
            .find("<string>")
            .with_context(|| format!("{} has no CFBundleShortVersionString string", self.rel))?
            + "<string>".len();
        let close = rest[open..]
            .find("</string>")
            .with_context(|| format!("{} has an unterminated version string", self.rel))?;
        Ok(rest[open..open + close].trim().to_string())
    }
}

/// Every `MARKETING_VERSION` in an Xcode project file. All targets must agree
/// (the app, widgets, quick-look extension and test bundles share the release
/// version); a split target fails as a malformed source rather than returning
/// whichever value was listed first.
pub struct XcodeMarketingSource {
    /// Repo-relative path to the `.pbxproj`.
    pub rel: &'static str,
}

impl VersionSource for XcodeMarketingSource {
    fn name(&self) -> &'static str {
        "xcode-marketing"
    }
    fn file(&self) -> &'static str {
        self.rel
    }
    fn version(&self, root: &Path) -> Result<String> {
        let raw = std::fs::read_to_string(root.join(self.rel))
            .with_context(|| format!("reading {}", self.rel))?;
        let marker = "MARKETING_VERSION = ";
        let mut versions = Vec::new();
        let mut rest = raw.as_str();
        while let Some(at) = rest.find(marker) {
            let after = &rest[at + marker.len()..];
            let end = after
                .find(';')
                .with_context(|| format!("{} has an unterminated MARKETING_VERSION", self.rel))?;
            versions.push(after[..end].trim().to_string());
            rest = &after[end + 1..];
        }
        let first = versions
            .first()
            .with_context(|| format!("{} has no MARKETING_VERSION", self.rel))?;
        if versions.iter().any(|version| version != first) {
            bail!(
                "{} has divergent MARKETING_VERSION entries: {versions:?}",
                self.rel
            );
        }
        Ok(first.clone())
    }
}

/// One reading, used by [`divergences`] so the consensus rule is a pure
/// function a fixture can exercise without touching the filesystem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    pub source: &'static str,
    pub file: String,
    pub version: String,
}

/// The consensus rule (M31 A2): every reading whose `version` differs from
/// `expected` is a [`Divergence`]. Pure so a fixture pins the acceptance row.
#[must_use]
pub fn divergences(expected: &str, readings: &[Reading]) -> Vec<Divergence> {
    readings
        .iter()
        .filter(|reading| reading.version != expected)
        .map(|reading| Divergence {
            source: reading.source,
            file: reading.file.clone(),
            found: reading.version.clone(),
            expected: expected.to_string(),
        })
        .collect()
}

/// The runner wiring the M31 source set: the Cargo workspace version
/// (canonical) plus the root `package.json`, every workspace `package.json`,
/// and the store-listing zip name.
pub struct VersionChecker {
    sources: Vec<Box<dyn VersionSource>>,
}

impl VersionChecker {
    /// The default source set the `version-check` CI step enforces.
    #[must_use]
    pub fn new() -> Self {
        let package_jsons: Vec<Box<dyn VersionSource>> = [
            "package.json",
            "packages/adapters/package.json",
            "packages/client/package.json",
            "packages/context-braid-vscode/package.json",
            "packages/extension/package.json",
            "packages/raycast/package.json",
            "packages/testkit/package.json",
        ]
        .into_iter()
        .map(|rel| Box::new(PackageJsonSource { rel }) as Box<dyn VersionSource>)
        .collect();
        Self {
            sources: {
                let mut sources: Vec<Box<dyn VersionSource>> = vec![Box::new(CargoWorkspaceSource)];
                sources.extend(package_jsons);
                sources.push(Box::new(StoreListingSource));
                for rel in [
                    "apps/ContextBraid/ContextBraid/Info.plist",
                    "apps/ContextBraid/Widgets/Info.plist",
                    "apps/ContextBraid/ArtifactQL/Info.plist",
                    "safari-app/ContextBraid/Info.plist",
                    "safari-app/ContextBraidExtension/Info.plist",
                ] {
                    sources.push(Box::new(XcodePlistSource { rel }));
                }
                for rel in [
                    "apps/ContextBraid/ContextBraid.xcodeproj/project.pbxproj",
                    "safari-app/ContextBraid.xcodeproj/project.pbxproj",
                ] {
                    sources.push(Box::new(XcodeMarketingSource { rel }));
                }
                sources
            },
        }
    }

    /// Reads every source and returns one [`Divergence`] per source whose
    /// version disagrees with the Cargo workspace version.
    ///
    /// # Errors
    ///
    /// Returns an error when the Cargo workspace version cannot be read (the
    /// reference must exist before any comparison is meaningful) or any source
    /// file is absent/malformed.
    pub fn check(&self, root: &Path) -> Result<Vec<Divergence>> {
        let expected = CargoWorkspaceSource.version(root)?;
        let mut readings = Vec::new();
        for source in &self.sources {
            // The Cargo source is the reference; skip re-reading it as a
            // reading (it would always agree with itself).
            if source.file() == CargoWorkspaceSource.file() {
                continue;
            }
            let version = source.version(root).with_context(|| {
                format!(
                    "version source `{}` ({}) is unreadable",
                    source.name(),
                    source.file()
                )
            })?;
            readings.push(Reading {
                source: source.name(),
                file: source.file().to_string(),
                version,
            });
        }
        Ok(divergences(&expected, &readings))
    }
}

impl Default for VersionChecker {
    fn default() -> Self {
        Self::new()
    }
}

/// The M31 A2 gate over the real tree.
///
/// `--check` is a no-op alias so the CI step mirrors the `codegen --check`
/// spelling (the gate is always a check).
///
/// # Errors
///
/// Returns an error listing every divergence when the versions are not
/// aligned, or when a source cannot be read.
pub fn run_version_check(args: &[String]) -> Result<()> {
    if args.iter().any(|a| a == "--check") {
        // no-op alias; the gate is always a check.
    }
    let root = repo_root();
    let divergences = VersionChecker::new().check(&root)?;
    if divergences.is_empty() {
        println!("version-check ok: every component version matches the Cargo workspace version");
        return Ok(());
    }
    eprintln!(
        "version-check: {} divergence(s) (M31 A2 — component versions must match the release PR):",
        divergences.len()
    );
    for divergence in &divergences {
        eprintln!(
            "  {} ({}): found `{}`, expected `{}`",
            divergence.source, divergence.file, divergence.found, divergence.expected
        );
    }
    bail!("version divergence found");
}

/// Workspace root, resolved relative to this crate's manifest directory
/// (shared shape with `main.rs`, `docs_lint` and `error_lint`).
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::{
        Reading, StoreListingSource, VersionChecker, VersionSource, XcodeMarketingSource,
        XcodePlistSource, divergences,
    };
    use std::path::PathBuf;

    /// M31 A2 — "CI fails if component versions diverge from the release
    /// PR."
    ///
    /// Pinned first because it is the acceptance row that makes the gate a
    /// gate: a component whose manifest still carries the old version while
    /// the release PR bumped Cargo.toml is exactly the drift CI must block.
    #[test]
    fn divergences_flags_components_off_the_release_version() {
        let expected = "0.3.0";
        let readings = [
            Reading {
                source: "package-json",
                file: "package.json".to_string(),
                version: "0.3.0".to_string(),
            },
            Reading {
                source: "package-json",
                file: "packages/extension/package.json".to_string(),
                version: "0.2.0".to_string(), // stale — the bug M31 A2 catches
            },
            Reading {
                source: "store-listing",
                file: "store-listing.yml".to_string(),
                version: "0.3.0".to_string(),
            },
        ];
        let found = divergences(expected, &readings);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].source, "package-json");
        assert_eq!(found[0].found, "0.2.0");
        assert_eq!(found[0].expected, "0.3.0");
    }

    /// A fully-aligned tree produces no divergences.
    #[test]
    fn divergences_is_empty_when_every_component_matches() {
        let expected = "0.2.0";
        let readings = [
            Reading {
                source: "package-json",
                file: "package.json".to_string(),
                version: "0.2.0".to_string(),
            },
            Reading {
                source: "store-listing",
                file: "store-listing.yml".to_string(),
                version: "0.2.0".to_string(),
            },
        ];
        let found = divergences(expected, &readings);
        assert_eq!(
            found.len(),
            0,
            "an aligned tree must have no divergences: {found:?}"
        );
    }

    /// The real tree is aligned: the default checker reports zero divergences
    /// over the workspace (the value `sync-version.mjs --check` also reaches).
    #[test]
    fn real_tree_is_aligned() -> anyhow::Result<()> {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .map_or_else(|| PathBuf::from("."), std::path::Path::to_path_buf);
        let divergences = VersionChecker::new().check(&root)?;
        assert!(
            divergences.is_empty(),
            "the workspace versions must stay aligned: {divergences:?}"
        );
        Ok(())
    }

    /// M32 T3 (`docs/milestones/M32.md`): the beta release bumps the
    /// workspace to a pre-release version (`0.5.0-beta.1`). The store-listing
    /// parser must read the *full* semver from the zip name — reading to the
    /// first dash truncated `0.5.0-beta.1` to `0.5.0` and failed the gate on
    /// an aligned tree. The plan line pinned: "Publish v0.5.0 beta".
    #[test]
    fn store_listing_parses_pre_release_versions() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let listing = dir.path().join("store-listing.yml");
        std::fs::write(
            &listing,
            "assets:\n  packageZip: packages/extension/.output/context-braidextension-0.5.0-beta.1-chrome.zip\n  firefoxZip: packages/extension/.output/context-braidextension-0.5.0-beta.1-firefox.zip\n",
        )?;
        let version = StoreListingSource.version(dir.path())?;
        assert_eq!(
            version, "0.5.0-beta.1",
            "the pre-release suffix survives the parse"
        );
        Ok(())
    }

    /// The Xcode plist parser reads the `CFBundleShortVersionString` value
    /// without requiring XML/plist dependencies.
    #[test]
    fn xcode_plist_reads_cfbundle_short_version() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(
            dir.path().join("Info.plist"),
            "<plist>\n<key>CFBundleShortVersionString</key>\n<string>0.95.0-beta.1</string>\n</plist>\n",
        )?;
        let version = XcodePlistSource { rel: "Info.plist" }.version(dir.path())?;
        assert_eq!(version, "0.95.0-beta.1");
        Ok(())
    }

    /// Xcode projects must agree on one `MARKETING_VERSION`; a split target
    /// is a hard error instead of a silent first-value pass.
    #[test]
    fn xcode_marketing_version_reads_one_agreed_value_and_rejects_split() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let project = dir.path().join("project.pbxproj");
        std::fs::write(
            &project,
            "buildSettings = { MARKETING_VERSION = 0.95.0-beta.1; };\nbuildSettings = { MARKETING_VERSION = 0.95.0-beta.1; };\n",
        )?;
        let source = XcodeMarketingSource {
            rel: "project.pbxproj",
        };
        assert_eq!(source.version(dir.path())?, "0.95.0-beta.1");
        std::fs::write(
            &project,
            "buildSettings = { MARKETING_VERSION = 0.95.0-beta.1; };\nbuildSettings = { MARKETING_VERSION = 1.0; };\n",
        )?;
        assert!(source.version(dir.path()).is_err());
        Ok(())
    }
}
