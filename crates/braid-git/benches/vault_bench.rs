//! M74 (`docs/milestones/M74.md`): timing benches for the credential chain
//! and the vault round-trip (INV-16: budgets are code). The chain resolves
//! once per forge client build; the redaction scan runs over every log and
//! diagnostics line, so it must stay flat and cheap.

use braid_git::vault::{ForgeVault, StoredGithubToken, pick_credential, redact_token};
use braid_platform::secrets::{MemorySecretStore, SecretStore};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use std::sync::Arc;

fn bench_credential_chain(c: &mut Criterion) {
    c.bench_function("credential_chain/vault-hit", |b| {
        b.iter(|| {
            black_box(pick_credential(
                Some(black_box("gho_vaultToken".to_string())),
                Some("ghp_env".to_string()),
                Some("ghp_env2".to_string()),
                Some("ghp_hosts".to_string()),
            ));
        });
    });
    c.bench_function("credential_chain/empty", |b| {
        b.iter(|| {
            black_box(pick_credential(None, None, None, None));
        });
    });
}

fn bench_vault_roundtrip(c: &mut Criterion) {
    let store = Arc::new(MemorySecretStore::default());
    let vault = ForgeVault::new(Arc::clone(&store) as Arc<dyn SecretStore>);
    let token = StoredGithubToken {
        access_token: "gho_benchToken0123456789".to_string(),
        refresh_token: Some("ghr_benchRefresh0123456789".to_string()),
        expires_at_ms: Some(1_796_371_200_000),
        scopes: vec!["repo".to_string(), "read:org".to_string()],
    };
    c.bench_function("vault/store+load", |b| {
        b.iter(|| {
            vault
                .store_github_token(black_box(&token))
                .unwrap_or_else(|_err| std::process::exit(1));
            black_box(vault.github_token().ok().flatten());
        });
    });
    c.bench_function("vault/clear", |b| {
        b.iter(|| {
            vault
                .clear_github_token()
                .unwrap_or_else(|_err| std::process::exit(1));
        });
    });
}

fn bench_redaction(c: &mut Criterion) {
    c.bench_function("redact/token-shaped", |b| {
        b.iter(|| {
            black_box(redact_token(black_box("gho_benchToken0123456789")));
        });
    });
    c.bench_function("redact/plain-text", |b| {
        b.iter(|| {
            black_box(redact_token(black_box("an ordinary log line")));
        });
    });
}

criterion_group!(
    vault_benches,
    bench_credential_chain,
    bench_vault_roundtrip,
    bench_redaction
);
criterion_main!(vault_benches);
