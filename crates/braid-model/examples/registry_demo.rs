//! Signed registry demo (M204, `docs/milestones/M204.md`): builds a
//! small registry index, signs it with a demo Ed25519 key, verifies it
//! fail-closed (A1), plans the T2/T3 updates for a reviewer-shaped
//! install state and shows the kill switch removing a revoked pack.
//!
//! Run with: cargo run -p braid-model --example `registry_demo`.

use braid_model::registry::{
    EntryKind, InstalledPack, RegistryEntry, RegistryIndex, RegistryState, Revocation,
    plan_updates, verify_index,
};
use std::collections::BTreeSet;

fn adapter(id: &str, version: &str) -> RegistryEntry {
    RegistryEntry {
        id: id.to_string(),
        kind: EntryKind::Adapter,
        version: version.to_string(),
        artifact_sha256: "a".repeat(64),
        url: format!("https://registry.example.org/packs/{id}-{version}.zip"),
        data_only: true,
        permissions: Vec::new(),
    }
}

fn plugin(id: &str, version: &str, permissions: &[&str]) -> RegistryEntry {
    RegistryEntry {
        id: id.to_string(),
        kind: EntryKind::Plugin,
        version: version.to_string(),
        artifact_sha256: "b".repeat(64),
        url: format!("https://registry.example.org/plugins/{id}-{version}.cbplugin"),
        data_only: false,
        permissions: permissions.iter().map(|p| (*p).to_string()).collect(),
    }
}

fn main() {
    // The registry operator signs the index once; the exact published
    // bytes are what the static host serves and the client verifies.
    let mut seed = [0u8; 32];
    seed[0] = 7;
    let operator = ed25519_dalek::SigningKey::from_bytes(&seed);
    let mut index = RegistryIndex {
        format_version: braid_model::registry::REGISTRY_FORMAT_VERSION,
        epoch: 12,
        generated_at_ms: 12_000,
        prev_index_sha256: None,
        entries: vec![
            adapter("claude", "1.3.0"),
            adapter("gemini", "2.0.0"),
            plugin("focus-helper", "0.4.0", &["read:sessions", "notify"]),
        ],
        revoked: vec![Revocation {
            id: "legacy-pack".to_string(),
            reason: "compromised build".to_string(),
        }],
        signature: None,
    };
    index.signature = Some(index.signed_with(&operator));
    let published = index.to_json().unwrap_or_default();
    println!(
        "published epoch {} ({} bytes)",
        index.epoch,
        published.len()
    );

    // A1: the fail-closed verifier — tampering any published byte is
    // rejected before any pack decision.
    let tampered = published.replace("1.3.0", "9.9.9");
    let verdict = verify_index(
        &tampered,
        &operator.verifying_key(),
        &RegistryState::default(),
    );
    println!("tampered index verdict: {verdict:?}");

    // The honest document verifies and yields the state the client
    // persists for the next poll (epoch + transparency chain head).
    let verified = verify_index(
        &published,
        &operator.verifying_key(),
        &RegistryState::default(),
    )
    .unwrap_or_else(|err| {
        eprintln!("the demo fixture must verify: {err}");
        std::process::exit(1);
    });
    println!(
        "accepted epoch {} with digest {}…",
        verified.index.epoch,
        &verified.digest[..16]
    );

    // T2/T3: adapters auto-update, the plugin's newer version needs the
    // per-version approval (the diff is what the UI shows), and the
    // kill switch removes the installed legacy pack.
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
    let mut approvals = BTreeSet::new();
    approvals.insert("focus-helper@0.4.0".to_string());

    println!("\nplan without the plugin approval:");
    for action in plan_updates(&verified, &installed, &BTreeSet::new()) {
        println!("  {:?} {} ({})", action.kind, action.id, action.reason);
    }
    println!("\nplan with focus-helper@0.4.0 approved:");
    for action in plan_updates(&verified, &installed, &approvals) {
        println!("  {:?} {} ({})", action.kind, action.id, action.reason);
    }
}
