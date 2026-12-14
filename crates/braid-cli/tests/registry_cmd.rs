//! M204 — the `braid registry` surface (`docs/milestones/M204.md`).
//!
//! The model-level A1 matrix (tamper, rollback, replay, chain, kill
//! switch) lives in `braid-model/tests/registry.rs`. These tests pin the
//! CLI-facing criteria, quoted for plan-fidelity:
//!
//! > **A2.** Updating adapters requires no app update and leaks no user
//! > data (egress test).
//! > **T3.** In-app browse/install/update/remove with permission diff;
//! > offline-safe.
//!
//! A2 pins the fetch shape: a bare GET of the operator's URL — no query
//! parameters, no cookies, no authorization header, nothing
//! user-derived — and nothing fetched unless the user runs the command.
//! T3 pins the offline path: verify and plan are pure file operations
//! (the CLI does not open a socket for them), and the plan carries the
//! permission diff the install/update UI renders.

use braid_cli::registry_cmd::{
    build_index_request, load_installed, plan_index, publisher_key, verify_index_file,
};
use braid_model::registry::{
    EntryKind, InstalledPack, RegistryEntry, RegistryIndex, RegistryState, Revocation,
    UpdateActionKind,
};
use std::path::PathBuf;

/// A deterministic publisher key (test-only seed).
fn publisher(seed: u8) -> ed25519_dalek::SigningKey {
    let mut bytes = [0u8; 32];
    bytes[0] = seed;
    ed25519_dalek::SigningKey::from_bytes(&bytes)
}

/// The published index document for one adapter update and one plugin
/// update, written to a temp file.
fn published_index() -> std::io::Result<(tempfile::TempDir, PathBuf, ed25519_dalek::SigningKey)> {
    let dir = tempfile::tempdir()?;
    let mut index = RegistryIndex {
        format_version: braid_model::registry::REGISTRY_FORMAT_VERSION,
        epoch: 7,
        generated_at_ms: 7_000,
        prev_index_sha256: None,
        entries: vec![
            RegistryEntry {
                id: "claude".to_string(),
                kind: EntryKind::Adapter,
                version: "1.3.0".to_string(),
                artifact_sha256: "a".repeat(64),
                url: "https://registry.example.org/packs/claude-1.3.0.zip".to_string(),
                data_only: true,
                permissions: Vec::new(),
            },
            RegistryEntry {
                id: "focus-helper".to_string(),
                kind: EntryKind::Plugin,
                version: "0.4.0".to_string(),
                artifact_sha256: "b".repeat(64),
                url: "https://registry.example.org/plugins/focus-helper-0.4.0.cbplugin".to_string(),
                data_only: false,
                permissions: vec!["read:sessions".to_string(), "notify".to_string()],
            },
        ],
        revoked: vec![Revocation {
            id: "legacy-pack".to_string(),
            reason: "compromised build".to_string(),
        }],
        signature: None,
    };
    let key = publisher(9);
    index.signature = Some(index.signed_with(&key));
    let path = dir.path().join("index.json");
    let document = index
        .to_json()
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    std::fs::write(&path, document)?;
    Ok((dir, path, key))
}

/// A2 (quoted above): the fetch request is a bare GET of the exact
/// operator URL — no query parameters, no cookies, no authorization
/// header, no user-derived data a host could fingerprint.
#[test]
fn a2_index_fetch_is_a_bare_get_with_no_user_data() {
    let client = reqwest::blocking::Client::new();
    let request = build_index_request(
        &client,
        "https://registry.example.org/context-braid/index.json",
    )
    .expect("the request builds");
    assert_eq!(request.method(), reqwest::Method::GET);
    assert_eq!(
        request.url().as_str(),
        "https://registry.example.org/context-braid/index.json",
        "the URL passes through unchanged"
    );
    assert!(request.url().query().is_none(), "no query parameters");
    for (name, _) in request.headers() {
        assert!(
            !matches!(
                name.as_str().to_ascii_lowercase().as_str(),
                "cookie" | "authorization" | "x-braid-install"
            ),
            "no user-identifying header: {name}"
        );
    }
}

/// T3 (quoted above): the offline path end to end — verify a signed
/// index from disk and plan updates against an installed-packs file
/// without opening a socket; adapters auto-apply, the unapproved plugin
/// version surfaces its permission diff, and the kill-switch pack plans
/// a removal.
#[test]
fn t3_offline_verify_and_plan_drive_the_browse_install_surface() {
    let (_dir, index_path, key) = published_index().expect("the fixture builds");
    let key_hex = braid_model::plugins::hex_encode(&key.verifying_key().to_bytes());

    // The publisher key round-trips through the same 64-hex spelling the
    // CLI flag takes.
    let parsed = publisher_key(&key_hex).expect("the key parses");
    let verified = verify_index_file(&index_path, &parsed, None).expect("verifies offline");
    assert_eq!(verified.index.epoch, 7);
    assert_eq!(verified.index.entries.len(), 2);

    // The accepted state persists (the next verify presents it as the
    // trusted state — the transparency chain head).
    let state_json = serde_json::to_string(&verified.state).expect("serialises");
    let dir = tempfile::tempdir().expect("tempdir");
    let state_path = dir.path().join("state.json");
    std::fs::write(&state_path, state_json).expect("write");
    let accepted: RegistryState =
        serde_json::from_str(&std::fs::read_to_string(&state_path).expect("read")).expect("parses");
    assert_eq!(accepted.epoch, 7);

    // The installed-packs document is the T3 browse/install input.
    let installed = vec![
        InstalledPack {
            id: "claude".to_string(),
            kind: EntryKind::Adapter,
            version: "1.2.0".to_string(),
            permissions: Vec::new(),
        },
        InstalledPack {
            id: "focus-helper".to_string(),
            kind: EntryKind::Plugin,
            version: "0.3.0".to_string(),
            permissions: vec!["read:sessions".to_string()],
        },
        InstalledPack {
            id: "legacy-pack".to_string(),
            kind: EntryKind::Adapter,
            version: "0.9.0".to_string(),
            permissions: Vec::new(),
        },
    ];
    let installed_path = dir.path().join("installed.json");
    std::fs::write(
        &installed_path,
        serde_json::to_string(&installed).expect("serialises"),
    )
    .expect("write");
    let loaded = load_installed(&installed_path).expect("loads");
    assert_eq!(loaded.len(), 3);

    let plan = plan_index(
        &index_path,
        &parsed,
        None,
        &loaded,
        &std::collections::BTreeSet::new(),
    )
    .expect("plans");
    let claude = plan
        .iter()
        .find(|a| a.id == "claude")
        .expect("adapter planned");
    assert!(matches!(claude.kind, UpdateActionKind::Apply));
    let plugin = plan
        .iter()
        .find(|a| a.id == "focus-helper")
        .expect("plugin planned");
    assert!(matches!(plugin.kind, UpdateActionKind::NeedsApproval));
    assert_eq!(plugin.diff.added, vec!["notify".to_string()]);
    let killed = plan
        .iter()
        .find(|a| a.id == "legacy-pack")
        .expect("kill switch planned");
    assert!(matches!(killed.kind, UpdateActionKind::Kill));
    assert_eq!(killed.reason, "compromised build");
}

/// A1 companion on the CLI surface: a tampered document fails with the
/// verification error in its context (the M15 error convention — the
/// message names what failed, not a bare unwrap).
#[test]
fn a1_tampered_document_fails_with_context() {
    let (_dir, index_path, key) = published_index().expect("the fixture builds");
    let tampered_path = index_path.with_extension("tampered.json");
    let bytes = std::fs::read_to_string(&index_path).expect("read");
    std::fs::write(&tampered_path, bytes.replace("1.3.0", "9.9.9")).expect("write");
    let parsed = publisher_key(&braid_model::plugins::hex_encode(
        &key.verifying_key().to_bytes(),
    ))
    .expect("the key parses");
    let err = verify_index_file(&tampered_path, &parsed, None)
        .expect_err("the tampered document is refused");
    assert!(
        err.to_string().contains("failed verification"),
        "the error carries the verification context: {err}"
    );
}
