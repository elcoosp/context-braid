//! M137 demo (`docs/milestones/M137.md` T1–T4): renders the three
//! capability templates (shell / python / no-network), verifies the HMAC
//! manifest, shows the concealed-vs-revealed output contract (T3) and the
//! A2 expiry/replay refusals. Deterministic and network-free (INV-08).
//!
//! ```sh
//! cargo run -p braid-daemon --example drop_prompt_demo
//! ```

use braid_daemon::drop_auth::{
    DropSessionRegistry, DropSessionScope, MAX_SESSION_TTL_MS, prompt_credential,
};
use braid_daemon::drop_prompt::{
    DropCapability::{NoNetwork, Python, Shell},
    DropPromptInputs, DropPromptManifest, manifest_key, record_manifest_use, render_prompt,
    verify_manifest,
};
use braid_platform::secrets::MemorySecretStore;
use std::sync::Arc;

fn main() {
    if let Err(err) = run() {
        eprintln!("demo failed: {err}");
        std::process::exit(1);
    }
}

fn run() -> anyhow::Result<()> {
    println!(
        "M137 Drop prompt generator v2 — per-capability templates + HMAC manifest (no network, INV-08)\n"
    );

    let store = Arc::new(MemorySecretStore::default());
    store.set_persistent(true);
    let registry = DropSessionRegistry::new(store.clone());
    let scope = DropSessionScope {
        repo: "elcoosp/agent-drops".into(),
        release_id: 42,
    };
    let now = 1_000_000_u64;
    let token = prompt_credential(&registry, scope.clone(), now)?;
    let key = manifest_key(store.as_ref())?;
    let manifest = DropPromptManifest::sign(&scope, now, MAX_SESSION_TTL_MS, &key)?;

    let inputs = DropPromptInputs {
        project: "my-project".into(),
        scope,
        token_id: token.id.clone(),
        token_secret: token.secret.clone(),
        manifest,
        folder_hint: None,
    };

    // T1: one template per capability; the checksum + .git instructions
    // are pinned by the snapshot tests.
    for capability in [Shell, Python, NoNetwork] {
        let output = render_prompt(capability, &inputs);
        println!(
            "T1 {} template: {} chars — sha256 instructions: {}, .git excluded: {}",
            capability.name(),
            output.prompt.chars().count(),
            output.prompt.contains("sha256"),
            output.prompt.contains(".git")
        );
    }

    // T3: the concealed output masks the secret but keeps the session id;
    // `revealed()` is what a `--reveal` copy hands to the pasteboard.
    let shell = render_prompt(Shell, &inputs);
    let concealed = shell.concealed();
    println!(
        "T3 concealed hides the secret: {} (the id stays: {}), auto-clear {} ms",
        !concealed.contains(&token.secret),
        concealed.contains(&token.id),
        braid_daemon::drop_prompt::clear_after_ms()
    );

    // T2/A2: the manifest verifies while live and refuses tampering,
    // expiry and replay.
    verify_manifest(&inputs.manifest, &key, now + 1_000)?;
    println!("T2 manifest verifies against the store key");
    let mut tampered = inputs.manifest.clone();
    tampered.release_id = 43;
    println!(
        "T2 tampered manifest refused: {}",
        verify_manifest(&tampered, &key, now + 1_000).is_err()
    );
    println!(
        "A2 expired manifest refused: {}",
        verify_manifest(&inputs.manifest, &key, inputs.manifest.expires_at_ms + 1).is_err()
    );
    record_manifest_use(store.as_ref(), &inputs.manifest, now + 1_000)?;
    println!(
        "A2 replayed manifest refused: {}",
        record_manifest_use(store.as_ref(), &inputs.manifest, now + 2_000).is_err()
    );
    Ok(())
}
