//! Criterion Drop-prompt bench (M137, `docs/milestones/M137.md`): the
//! generator's hot paths — the HMAC manifest sign/verify chain and the
//! three template renders. Deterministic and network-free (INV-08; the
//! M24 discipline). Runs with `cargo bench -p braid-daemon --bench
//! drop_prompt_criterion`.

use braid_daemon::drop_auth::{DropSessionScope, MAX_SESSION_TTL_MS};
use braid_daemon::drop_prompt::{
    DropCapability::{NoNetwork, Python, Shell},
    DropPromptInputs, DropPromptManifest, manifest_key, render_prompt, verify_manifest,
};
use braid_platform::secrets::MemorySecretStore;
use criterion::{Criterion, criterion_group, criterion_main};
use std::sync::Arc;

fn scope() -> DropSessionScope {
    DropSessionScope {
        repo: "elcoosp/agent-drops".into(),
        release_id: 42,
    }
}

fn bench_manifest_sign_verify(criterion: &mut Criterion) {
    let store = Arc::new(MemorySecretStore::default());
    store.set_persistent(true);
    let key = manifest_key(store.as_ref()).unwrap_or_else(|_err| std::process::exit(1));
    criterion.bench_function("drop_prompt_manifest_sign_verify", |b| {
        b.iter(|| {
            let signed = DropPromptManifest::sign(&scope(), 1_000_000, MAX_SESSION_TTL_MS, &key);
            let manifest = bench_exit(signed);
            let verified = verify_manifest(&manifest, &key, 1_100_000);
            if verified.is_err() {
                eprintln!("bench verify failed");
                std::process::exit(1);
            }
        });
    });
}

fn bench_render_templates(criterion: &mut Criterion) {
    let store = Arc::new(MemorySecretStore::default());
    store.set_persistent(true);
    let key = manifest_key(store.as_ref()).unwrap_or_else(|_err| std::process::exit(1));
    let signed = DropPromptManifest::sign(&scope(), 1_000_000, MAX_SESSION_TTL_MS, &key);
    let manifest = bench_exit(signed);
    let inputs = DropPromptInputs {
        project: "my-project".into(),
        scope: scope(),
        token_id: "drop-session-bench0".into(),
        token_secret: "bench-secret-0123456789abcdef".into(),
        manifest,
        folder_hint: None,
    };
    criterion.bench_function("drop_prompt_render_shell", |b| {
        b.iter(|| render_prompt(Shell, &inputs).prompt.chars().count());
    });
    criterion.bench_function("drop_prompt_render_python", |b| {
        b.iter(|| render_prompt(Python, &inputs).prompt.chars().count());
    });
    criterion.bench_function("drop_prompt_render_nonetwork", |b| {
        b.iter(|| render_prompt(NoNetwork, &inputs).prompt.chars().count());
    });
}

/// Exits the bench process on error (expect/panic stay denied outside
/// tests; criterion closures cannot `?`).
fn bench_exit<T>(result: Result<T, anyhow::Error>) -> T {
    match result {
        Ok(value) => value,
        Err(err) => {
            eprintln!("bench failed: {err}");
            std::process::exit(1);
        }
    }
}

criterion_group!(
    drop_prompt_benches,
    bench_manifest_sign_verify,
    bench_render_templates,
);
criterion_main!(drop_prompt_benches);
