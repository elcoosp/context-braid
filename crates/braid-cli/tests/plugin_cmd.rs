//! M203 — Plugin SDK, templates and developer mode
//! (`docs/milestones/M203.md`).
//!
//! The first failing tests encode the milestone's acceptance criteria,
//! quoted for plan-fidelity:
//!
//! > **A1.** A new contributor builds and runs a sample plugin
//! > following the guide in < 30 minutes (timed usability test).
//! > **A2.** `braid plugin test` runs conformance and security
//! > linting.
//!
//! and the scope they pin:
//!
//! > **T1.** SDKs (TypeScript, Python, Rust), `braid plugin
//! > new/dev/test/pack`, hot-reload dev mode.
//! > **T2.** Documentation, 5 example plugins, conformance suite.
//! > **T3.** Publishing guide and review checklist.
//!
//! The A1 test drives the real contributor path end to end: `plugin
//! new` (Rust template, pointing at the workspace SDK), a real
//! `cargo build` of the scaffold, the conformance gate, `plugin dev`
//! and `plugin pack` (signed). The conformance checks reuse the
//! daemon's own stdio transport — what `plugin test` verifies is what
//! the host speaks.

use braid_cli::cli_args::PluginLang;
use braid_cli::plugin_cmd::{lang_from_value_enum, lint_manifest, scaffold_new};
use braid_cli::plugin_devtest::{dev_run, test_plugin};
use braid_model::plugins::{PluginManifest, validate};
use std::path::Path;

/// The workspace SDK crate (the scaffold's `--sdk-path`).
fn sdk_path() -> anyhow::Result<std::path::PathBuf> {
    Ok(Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../braid-plugin-sdk")
        .canonicalize()?)
}

/// Builds the scaffolded Rust plugin with a fresh target dir (offline:
/// every dependency is already in the local cargo cache).
fn build_scaffold(dir: &Path, target: &Path) -> anyhow::Result<()> {
    let spawn = std::process::Command::new(env!("CARGO"))
        .args([
            "build",
            "--release",
            "--offline",
            "--manifest-path",
            &dir.join("Cargo.toml").display().to_string(),
            "--target-dir",
            &target.display().to_string(),
        ])
        .env(
            "RUSTUP_HOME",
            std::env::var("RUSTUP_HOME").unwrap_or_default(),
        )
        .env(
            "CARGO_HOME",
            std::env::var("CARGO_HOME").unwrap_or_default(),
        )
        .status()?;
    anyhow::ensure!(spawn.success(), "the scaffold must build: {spawn}");
    Ok(())
}

/// A2 — "`braid plugin test` runs conformance and security linting".
/// A manifest with a relative entry and a wildcard host fails the
/// gate with the stable lint tokens before any child is spawned.
#[test]
fn a2_test_rejects_an_invalid_manifest() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("bad-plugin");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join("manifest.json"),
        r#"{
            "id": "bad-plugin",
            "name": "Bad Plugin",
            "version": "0.1.0",
            "api_version": 1,
            "entry": { "command": "true", "args": [] },
            "capabilities": { "network_hosts": ["*"] }
        }"#,
    )?;
    let (ok, checks, findings) = test_plugin(&dir, true)?;
    assert!(!ok, "an invalid manifest must fail the gate");
    assert!(
        checks
            .iter()
            .any(|c| c.name == "manifest_schema" && !c.passed),
        "the schema check must fail: {checks:?}"
    );
    let tokens: Vec<&str> = findings.iter().map(|f| f.token.as_str()).collect();
    assert!(
        tokens.contains(&"relative_entry"),
        "lint tokens: {tokens:?}"
    );
    assert!(tokens.contains(&"bad_host"), "lint tokens: {tokens:?}");
    // The lint surface itself (the standalone rule set): an unsigned
    // manifest warns; a metacharacter in the argv errors.
    let manifest: PluginManifest =
        serde_json::from_str(&std::fs::read_to_string(dir.join("manifest.json"))?)?;
    let mut with_arg = manifest.clone();
    with_arg.entry.args = vec!["status; rm -rf /".to_string()];
    let lint_findings = lint_manifest(&with_arg);
    let lint_tokens: Vec<&str> = lint_findings.iter().map(|f| f.token.as_str()).collect();
    assert!(
        lint_tokens.contains(&"argument_injection"),
        "{lint_tokens:?}"
    );
    assert!(lint_tokens.contains(&"unsigned"), "{lint_tokens:?}");
    Ok(())
}

/// A1 — the 30-minute contributor path, scripted end to end: scaffold
/// (Rust) → build → conformance → dev → signed pack. The pack's signed
/// manifest verifies against the matching public key (T3).
#[test]
fn a1_scaffold_build_conform_dev_pack_round_trip() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = scaffold_new(
        "hello-plugin",
        lang_from_value_enum(&PluginLang::Rust),
        tmp.path(),
        Some(&sdk_path()?),
    )?;
    // The scaffold's manifest must validate as-is (entry = the future
    // release binary, an absolute path).
    let manifest: PluginManifest =
        serde_json::from_str(&std::fs::read_to_string(dir.join("manifest.json"))?)?;
    assert_eq!(
        validate(&manifest),
        Vec::new(),
        "scaffold manifest must validate"
    );

    // Build (the guide's `cargo build --release`). The target dir is the
    // plugin's own: the scaffold's manifest entry points at
    // `<plugin>/target/release/<bin>`, and the conformance gate checks the
    // entry artefact there before driving the child.
    let target = dir.join("target");
    build_scaffold(&dir, &target)?;

    // The conformance gate + dev mode pass against the real child.
    let (ok, checks, _findings) = test_plugin(&dir, false)?;
    assert!(ok, "the scaffold must pass conformance: {checks:?}");
    assert!(
        checks.iter().all(|check| check.passed),
        "all three conformance checks pass: {checks:?}"
    );
    assert!(dev_run(&dir, false, 1)?, "dev mode reports the same gate");

    // Signed pack (T3): the archive lands, CONTENTS.sha256 rides along
    // and the manifest signature verifies against the derived key.
    let seed = [42u8; 32];
    let key = ed25519_dalek::SigningKey::from_bytes(&seed);
    let archive = braid_cli::plugin_cmd::pack_plugin(
        &dir,
        Some(&tmp.path().join("hello.cbplugin")),
        Some(&braid_model::plugins::hex_encode(&seed)),
    )?;
    assert!(archive.exists(), "the archive exists");
    let signed: PluginManifest =
        serde_json::from_str(&std::fs::read_to_string(dir.join("manifest.json"))?)?;
    assert!(signed.signature.is_some(), "pack signed the manifest");
    signed
        .verify_signature(&key.verifying_key())
        .expect("the signature verifies");
    let zip = std::fs::File::open(&archive)?;
    let mut archive_reader = zip::ZipArchive::new(std::io::BufReader::new(zip))?;
    let names: Vec<String> = (0..archive_reader.len())
        .map(|i| {
            archive_reader
                .by_index(i)
                .expect("entry")
                .name()
                .expect("entry name")
                .to_string()
        })
        .collect();
    assert!(
        names.iter().any(|name| name.ends_with("CONTENTS.sha256")),
        "the archive carries CONTENTS.sha256: {names:?}"
    );
    assert!(
        names.iter().any(|name| name.ends_with("src/main.rs")),
        "the archive carries the plugin sources: {names:?}"
    );
    Ok(())
}

/// T1 — the TypeScript and Python scaffolds are complete, valid
/// plugin projects out of the box (their SDK file ships alongside and
/// the entry resolves), so the same gate accepts them.
#[test]
fn t1_ts_and_python_scaffolds_are_valid_and_conform() -> anyhow::Result<()> {
    // (name, language, the SDK file the scaffold ships alongside).
    const SCRIPT_LANGS: &[(&str, PluginLang, &str)] = &[
        ("ts-plugin", PluginLang::Ts, "braid-plugin-sdk.mjs"),
        ("python-plugin", PluginLang::Python, "braid_plugin_sdk.py"),
    ];
    let tmp = tempfile::tempdir()?;
    for (name, lang, sdk_file) in SCRIPT_LANGS {
        let dir = scaffold_new(name, lang_from_value_enum(lang), tmp.path(), None)?;
        let manifest: PluginManifest =
            serde_json::from_str(&std::fs::read_to_string(dir.join("manifest.json"))?)?;
        assert_eq!(
            validate(&manifest),
            Vec::new(),
            "{lang:?} scaffold manifest must validate"
        );
        assert!(
            dir.join(sdk_file).exists(),
            "the {sdk_file} SDK ships with the scaffold"
        );
        // No build step: the conformance gate drives the script child
        // directly (`/usr/bin/env node|python3 ...`).
        let (ok, checks, _findings) = test_plugin(&dir, false)?;
        assert!(ok, "the {lang:?} scaffold passes conformance: {checks:?}");
    }
    Ok(())
}
