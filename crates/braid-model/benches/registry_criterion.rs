//! Criterion timing bench for the M204 signed registry
//! (`docs/milestones/M204.md`): the fail-closed verification of a
//! 128-entry published index (signature + epoch + transparency chain +
//! kill switch + entry validation — the pre-decision gate every client
//! runs per registry poll) and the update plan over 64 installed packs
//! (INV-16: budgets are code). Runs with
//! `cargo bench -p braid-model --bench registry_criterion`.

use braid_model::plugins::hex_encode;
use braid_model::registry::{
    EntryKind, InstalledPack, RegistryEntry, RegistryIndex, RegistryState, plan_updates,
    verify_index,
};
use criterion::{Criterion, criterion_group, criterion_main};
use std::collections::BTreeSet;
use std::hint::black_box;

const ENTRY_COUNT: usize = 128;
const INSTALLED_COUNT: usize = 64;

fn entry(index: usize) -> RegistryEntry {
    let id = format!("pack-{index:04}");
    RegistryEntry {
        id: id.clone(),
        kind: if index.is_multiple_of(4) {
            EntryKind::Plugin
        } else {
            EntryKind::Adapter
        },
        version: format!("1.{}.0", index % 9),
        artifact_sha256: hex_encode(&[u8::try_from(index % 251).unwrap_or(0); 32]),
        url: format!("https://registry.example.org/packs/{id}.zip"),
        data_only: !index.is_multiple_of(4),
        permissions: vec![format!("read:channel-{index}"), "notify".to_string()],
    }
}

fn published(key: &ed25519_dalek::SigningKey) -> String {
    let mut index = RegistryIndex {
        format_version: braid_model::registry::REGISTRY_FORMAT_VERSION,
        epoch: 41,
        generated_at_ms: 41_000,
        prev_index_sha256: None,
        entries: (0..ENTRY_COUNT).map(entry).collect(),
        revoked: vec![braid_model::registry::Revocation {
            id: "pack-9127".to_string(),
            reason: "compromised build".to_string(),
        }],
        signature: None,
    };
    index.signature = Some(index.signed_with(key));
    index.to_json().unwrap_or_default()
}

fn installed() -> Vec<InstalledPack> {
    (0..INSTALLED_COUNT)
        .map(|index| InstalledPack {
            id: format!("pack-{index:04}"),
            kind: if index % 4 == 0 {
                EntryKind::Plugin
            } else {
                EntryKind::Adapter
            },
            // One minor behind the offered versions so the plan covers
            // the real update path (adapters auto-apply, plugins wait).
            version: format!("0.{}.0", index % 9),
            permissions: vec![format!("read:channel-{index}")],
        })
        .collect()
}

fn bench_verify(group: &mut Criterion) {
    let mut seed = [0u8; 32];
    seed[0] = 33;
    let key = ed25519_dalek::SigningKey::from_bytes(&seed);
    let document = published(&key);
    group.bench_function("verify_index_128_entries", |b| {
        b.iter(|| {
            verify_index(
                black_box(&document),
                &key.verifying_key(),
                &RegistryState::default(),
            )
        });
    });
}

fn bench_plan(group: &mut Criterion) {
    let mut seed = [0u8; 32];
    seed[0] = 33;
    let key = ed25519_dalek::SigningKey::from_bytes(&seed);
    let document = published(&key);
    let verified = verify_index(&document, &key.verifying_key(), &RegistryState::default())
        .unwrap_or_else(|err| {
            eprintln!("the bench fixture must verify: {err}");
            std::process::exit(1);
        });
    let packs = installed();
    let mut approvals = BTreeSet::new();
    approvals.insert("pack-0004@1.4.0".to_string());
    group.bench_function("plan_updates_64_installed", |b| {
        b.iter(|| {
            plan_updates(
                black_box(&verified),
                black_box(&packs),
                black_box(&approvals),
            )
        });
    });
}

criterion_group!(benches, bench_verify, bench_plan);
criterion_main!(benches);
