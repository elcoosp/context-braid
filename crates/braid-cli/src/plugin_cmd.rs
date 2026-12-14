//! The M203 `braid plugin` surface (`docs/milestones/M203.md` T1/T3):
//! `new` scaffolds a plugin from the embedded templates, `pack` builds
//! the distributable archive (with an optional EdDSA manifest
//! signature), and the shared manifest security lint backs `plugin
//! test` (A2: "runs conformance and security linting").
//!
//! > **T1.** SDKs (TypeScript, Python, Rust), `braid plugin
//! > new/dev/test/pack`, hot-reload dev mode.
//! > **T3.** Publishing guide and review checklist.
//!
//! The scaffold is the A1 path ("a new contributor builds and runs a
//! sample plugin following the guide in < 30 minutes"): `braid plugin
//! new` writes a complete, buildable project per language — the Rust
//! template depends on the workspace SDK crate (`--sdk-path`), the
//! TypeScript and Python templates carry their SDK file alongside
//! (`docs/plugins/sdk/`, the single source of truth). `pack` never
//! invents content: the archive is the plugin directory plus a
//! generated `CONTENTS.sha256`.

use crate::cli::PluginCommand;
use anyhow::{Result, anyhow, bail};
use braid_model::plugins::PluginManifest;
use serde_json::json;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};

/// Shell metacharacters a manifest entry argument must not carry (the
/// M180 T3 argument-injection vocabulary; `plugin test` lints this as
/// an error because the host spawns argv-direct and would pass them
/// through literally).
const SHELL_METACHARS: &[&str] = &[";", "|", "&&", "||", "`", "$(", ">", "<", "\n"];

/// The embedded templates (single source of truth per language; the
/// TypeScript/Python SDK files live in `docs/plugins/sdk/` so the
/// guide and the templates can never drift apart).
const RUST_MAIN_TEMPLATE: &str = include_str!("plugin_templates/rust_main.tmpl.rs");
const RUST_CARGO_TEMPLATE: &str = include_str!("plugin_templates/rust_Cargo.tmpl.toml");
const TS_PLUGIN_TEMPLATE: &str = include_str!("plugin_templates/ts_plugin.tmpl.mjs");
const TS_SDK_SOURCE: &str = include_str!("../../../docs/plugins/sdk/braid-plugin-sdk.mjs");
const PY_PLUGIN_TEMPLATE: &str = include_str!("plugin_templates/py_plugin.tmpl.py");
const PY_SDK_SOURCE: &str = include_str!("../../../docs/plugins/sdk/braid_plugin_sdk.py");
const MANIFEST_TEMPLATE: &str = include_str!("plugin_templates/manifest.tmpl.json");
const README_TEMPLATE: &str = include_str!("plugin_templates/README.tmpl.md");

/// Dispatches `braid plugin <sub>` (the `cli_run` wire-up).
///
/// # Errors
///
/// Wraps every failure as [`CliError::Operation`] (exit 1); usage
/// errors are clap's.
pub fn dispatch(command: PluginCommand) -> Result<()> {
    match command {
        PluginCommand::New {
            name,
            path,
            lang,
            sdk_path,
        } => {
            let parent = path.unwrap_or_else(|| PathBuf::from("."));
            let lang = lang_from_value_enum(&lang);
            let dir = scaffold_new(&name, lang, &parent, sdk_path.as_deref())?;
            println!("scaffolded {lang:?} plugin at {}", dir.display());
            println!(
                "next: build it, then `braid plugin dev {}` (see {}/README.md)",
                dir.display(),
                dir.display()
            );
            Ok(())
        }
        PluginCommand::Dev {
            path,
            watch,
            max_restarts,
        } => {
            let ok = crate::plugin_devtest::dev_run(&path, watch, max_restarts)?;
            if !ok {
                bail!("the conformance gate failed for {}", path.display());
            }
            Ok(())
        }
        PluginCommand::Test { path } => {
            let (ok, checks, findings) = crate::plugin_devtest::test_plugin(&path, false)?;
            for check in &checks {
                println!(
                    "[{}] {}{}",
                    if check.passed { "pass" } else { "FAIL" },
                    check.name,
                    if check.detail.is_empty() {
                        String::new()
                    } else {
                        format!(" — {}", check.detail)
                    }
                );
            }
            for finding in &findings {
                println!(
                    "[lint:{:?}] {}: {}",
                    finding.severity, finding.token, finding.detail
                );
            }
            if ok {
                println!("plugin test: all checks passed");
            } else {
                bail!("plugin test failed for {}", path.display());
            }
            Ok(())
        }
        PluginCommand::Pack {
            path,
            out,
            sign_key,
        } => {
            let archive = pack_plugin(&path, out.as_deref(), sign_key.as_deref())?;
            println!("packed {}", archive.display());
            Ok(())
        }
    }
}

/// The supported scaffold languages (T1: the three SDKs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScaffoldLang {
    /// The Rust SDK (`crates/braid-plugin-sdk`).
    Rust,
    /// The TypeScript SDK (`docs/plugins/sdk/braid-plugin-sdk.mjs`).
    Ts,
    /// The Python SDK (`docs/plugins/sdk/braid_plugin_sdk.py`).
    Python,
}

impl ScaffoldLang {
    /// Parses the `--lang` value.
    ///
    /// # Errors
    ///
    /// Unknown language names.
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "rust" => Ok(Self::Rust),
            "ts" => Ok(Self::Ts),
            "python" => Ok(Self::Python),
            other => Err(anyhow!(
                "unknown language {other:?} (supported: rust, ts, python)"
            )),
        }
    }

    /// The clap display name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::Ts => "ts",
            Self::Python => "python",
        }
    }
}

impl std::fmt::Display for ScaffoldLang {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Bridges the clap value enum to the scaffold language (one source of
/// truth for the spellings).
#[must_use]
pub fn lang_from_value_enum(value: &crate::cli_args::PluginLang) -> ScaffoldLang {
    match value {
        crate::cli_args::PluginLang::Rust => ScaffoldLang::Rust,
        crate::cli_args::PluginLang::Ts => ScaffoldLang::Ts,
        crate::cli_args::PluginLang::Python => ScaffoldLang::Python,
    }
}

/// Ensures `name` is a safe directory + plugin id (`[a-z0-9-]+`, the
/// manifest id rule).
///
/// # Errors
///
/// Names outside the rule (path separators, dots, uppercase).
pub fn validate_plugin_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.len() <= braid_model::plugins::MAX_ID_BYTES
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(())
    } else {
        bail!("plugin name {name:?} must be [a-z0-9-] and <= 64 bytes");
    }
}

/// Scaffolds a plugin project at `<parent>/<name>` (T1). The manifest
/// entry points at the artefact the language's build step produces;
/// `plugin test` explains a missing artefact.
///
/// # Errors
///
/// Existing target directory, bad name, or an unresolvable SDK path
/// (Rust) — the error names the fix.
pub fn scaffold_new(
    name: &str,
    lang: ScaffoldLang,
    parent: &Path,
    sdk_path: Option<&Path>,
) -> Result<PathBuf> {
    validate_plugin_name(name)?;
    let dir = parent.join(name);
    if dir.exists() {
        bail!(
            "{} already exists — pick another name or --path",
            dir.display()
        );
    }
    std::fs::create_dir_all(&dir)?;
    let abs_dir = dir.canonicalize().unwrap_or(dir.clone());

    let entry = match lang {
        ScaffoldLang::Rust => {
            let sdk = sdk_path
                .map(Path::to_path_buf)
                .or_else(|| std::env::var_os("BRAID_PLUGIN_SDK_PATH").map(PathBuf::from))
                .ok_or_else(|| anyhow!(
                    "the Rust template needs the SDK crate location: pass --sdk-path (the workspace path, e.g. <repo>/crates/braid-plugin-sdk) or set BRAID_PLUGIN_SDK_PATH"
                ))?;
            let cargo = RUST_CARGO_TEMPLATE
                .replace("{{PLUGIN_ID}}", name)
                .replace("{{SDK_PATH}}", &sdk.display().to_string());
            std::fs::write(dir.join("Cargo.toml"), cargo)?;
            std::fs::write(
                dir.join("src_main.rs"),
                RUST_MAIN_TEMPLATE.replace("{{PLUGIN_ID}}", name),
            )?;
            // The template's `src_main.rs` becomes `src/main.rs` (the
            // scaffold stays a plain directory write; rename here).
            std::fs::create_dir_all(dir.join("src"))?;
            std::fs::rename(dir.join("src_main.rs"), dir.join("src").join("main.rs"))?;
            abs_dir.join("target/release").join(name)
        }
        ScaffoldLang::Ts => {
            std::fs::write(dir.join("braid-plugin-sdk.mjs"), TS_SDK_SOURCE)?;
            std::fs::write(
                dir.join("plugin.mjs"),
                TS_PLUGIN_TEMPLATE.replace("{{PLUGIN_ID}}", name),
            )?;
            std::fs::write(
                dir.join("package.json"),
                json!({ "name": name, "private": true, "type": "module" }).to_string(),
            )?;
            // `/usr/bin/env node` keeps the entry absolute without
            // baking a node install path into the manifest.
            abs_dir.join("plugin.mjs")
        }
        ScaffoldLang::Python => {
            std::fs::write(dir.join("braid_plugin_sdk.py"), PY_SDK_SOURCE)?;
            std::fs::write(
                dir.join("plugin.py"),
                PY_PLUGIN_TEMPLATE.replace("{{PLUGIN_ID}}", name),
            )?;
            abs_dir.join("plugin.py")
        }
    };

    // The entry argv: for Rust the built binary; for ts/python the
    // `/usr/bin/env <runtime> <script>` pair.
    let (command, args) = match lang {
        ScaffoldLang::Rust => (entry.display().to_string(), Vec::new()),
        ScaffoldLang::Ts => (
            "/usr/bin/env".to_string(),
            vec!["node".to_string(), entry.display().to_string()],
        ),
        ScaffoldLang::Python => (
            "/usr/bin/env".to_string(),
            vec!["python3".to_string(), entry.display().to_string()],
        ),
    };
    let manifest_text = MANIFEST_TEMPLATE
        .replace("{{PLUGIN_ID}}", name)
        .replace("{{PLUGIN_NAME}}", name)
        .replace("{{ENTRY_COMMAND}}", &command)
        .replace(
            "{{ENTRY_ARGS}}",
            &serde_json::to_string(&args).unwrap_or_else(|_| "[]".to_string()),
        );
    std::fs::write(dir.join("manifest.json"), manifest_text)?;
    std::fs::write(
        dir.join("README.md"),
        README_TEMPLATE.replace("{{PLUGIN_ID}}", name).replace(
            "{{BUILD_STEP}}",
            match lang {
                ScaffoldLang::Rust => "cargo build --release",
                ScaffoldLang::Ts | ScaffoldLang::Python => {
                    "nothing to build — run `braid plugin test` directly"
                }
            },
        ),
    )?;
    Ok(dir)
}

/// One manifest security-lint finding (A2). `Severity::Error` fails
/// `plugin test`; `Severity::Warning` prints and passes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LintFinding {
    /// How bad the finding is.
    pub severity: LintSeverity,
    /// The stable token (the validate taxonomy or the lint rule name).
    pub token: String,
    /// The human detail.
    pub detail: String,
}

/// The lint severity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LintSeverity {
    /// Fails the test.
    Error,
    /// Printed, non-failing.
    Warning,
}

/// The manifest security lint (A2): schema validation first (every
/// [`PluginError`] is an error-severity finding), then the hygiene
/// rules validation cannot express — shell metacharacters in the entry
/// argv, a root write dir, an unsigned manifest.
#[must_use]
pub fn lint_manifest(manifest: &PluginManifest) -> Vec<LintFinding> {
    let mut findings = Vec::new();
    for error in braid_model::plugins::validate(manifest) {
        findings.push(LintFinding {
            severity: LintSeverity::Error,
            token: error.as_str().to_string(),
            detail: error.to_string(),
        });
    }
    for arg in &manifest.entry.args {
        if SHELL_METACHARS.iter().any(|meta| arg.contains(meta)) {
            findings.push(LintFinding {
                severity: LintSeverity::Error,
                token: "argument_injection".to_string(),
                detail: format!("entry argument {arg:?} carries a shell metacharacter"),
            });
        }
    }
    if manifest
        .capabilities
        .write_dirs
        .iter()
        .any(|dir| dir == "/")
    {
        findings.push(LintFinding {
            severity: LintSeverity::Error,
            token: "root_write_dir".to_string(),
            detail: "a write dir of / declares the whole filesystem".to_string(),
        });
    }
    if manifest.signature.is_none() {
        findings.push(LintFinding {
            severity: LintSeverity::Warning,
            token: "unsigned".to_string(),
            detail: "the manifest carries no EdDSA signature (pack with --sign-key to add one)"
                .to_string(),
        });
    }
    findings
}

/// Packs the plugin directory into `<id>-<version>.cbplugin` (T1):
/// every file under `dir` except build artefacts, plus a generated
/// `CONTENTS.sha256`, plus (with `sign_key`) the EdDSA-signed manifest.
///
/// # Errors
///
/// I/O failures, an invalid manifest, or a malformed signing key.
pub fn pack_plugin(dir: &Path, out: Option<&Path>, sign_key: Option<&str>) -> Result<PathBuf> {
    let manifest_path = dir.join("manifest.json");
    let text = std::fs::read_to_string(&manifest_path)
        .map_err(|err| anyhow!("reading {}: {err}", manifest_path.display()))?;
    let mut manifest: PluginManifest = serde_json::from_str(&text)
        .map_err(|err| anyhow!("{} is not a valid manifest: {err}", manifest_path.display()))?;
    let errors = braid_model::plugins::validate(&manifest);
    if !errors.is_empty() {
        bail!(
            "the manifest failed validation: {}",
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ")
        );
    }

    // Optional EdDSA signing (T3/M204 seam): the signature covers the
    // canonical manifest bytes (everything but the signature).
    if let Some(seed_hex) = sign_key {
        let seed_bytes = braid_model::plugins::hex_decode(seed_hex)
            .ok_or_else(|| anyhow!("--sign-key must be 64 hex chars (an Ed25519 seed)"))?;
        let seed: [u8; 32] = seed_bytes
            .try_into()
            .map_err(|_| anyhow!("--sign-key must decode to exactly 32 bytes"))?;
        let key = ed25519_dalek::SigningKey::from_bytes(&seed);
        manifest.signature = Some(manifest.signed_with(&key));
        // The signed manifest replaces the on-disk one in the archive
        // (and on disk, so `plugin test` verifies what was packed).
        std::fs::write(&manifest_path, serde_json::to_string_pretty(&manifest)?)?;
    }

    // Collect the payload: every regular file, excluding build
    // artefacts and previous archives (INV-13: bounded inputs).
    let mut files = Vec::new();
    collect_files(dir, dir, &mut files)?;
    files.sort();
    let mut contents = String::new();
    for (rel, abs) in &files {
        let bytes = std::fs::read(abs)?;
        let digest = {
            use sha2::{Digest, Sha256};
            let mut hasher = Sha256::new();
            hasher.update(&bytes);
            braid_model::plugins::hex_encode(&hasher.finalize())
        };
        let _ = writeln!(contents, "{digest}  {rel}"); // writeln! to a String cannot fail (M29 rationale)
    }

    let archive_path = out.map_or_else(
        || dir.join(format!("{}-{}.cbplugin", manifest.id, manifest.version)),
        Path::to_path_buf,
    );
    let file = std::fs::File::create(&archive_path)
        .map_err(|err| anyhow!("creating {}: {err}", archive_path.display()))?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(0o600);
    for (rel, abs) in &files {
        zip.start_file(
            format!("{}-/{}/{}", manifest.id, manifest.version, rel),
            options,
        )
        .map_err(|err| anyhow!("zipping {rel}: {err}"))?;
        let bytes = std::fs::read(abs)?;
        zip.write_all(&bytes)?;
    }
    zip.start_file(
        format!("{}-{}/CONTENTS.sha256", manifest.id, manifest.version),
        options,
    )
    .map_err(|err| anyhow!("zipping CONTENTS.sha256: {err}"))?;
    zip.write_all(contents.as_bytes())?;
    zip.finish()?;
    Ok(archive_path)
}

/// Walks `dir` collecting `(relative, absolute)` pairs for every
/// regular file, skipping `target/`, `.git/` and `*.cbplugin`.
fn collect_files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let rel = path
            .strip_prefix(root)
            .map_err(|err| anyhow!("relativising {}: {err}", path.display()))?
            .to_string_lossy()
            .into_owned();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if name == "target" || name == ".git" {
                continue;
            }
            collect_files(root, &path, out)?;
        } else if !name.ends_with(".cbplugin") {
            out.push((rel, path));
        }
    }
    Ok(())
}
