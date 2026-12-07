//! M74 (`docs/milestones/M74.md`) — the credential vault demonstrated over
//! the in-memory secret store. Run with:
//!
//! ```text
//! cargo run -p braid-git --example forge_vault_demo
//! ```
//!
//! The demo stores a token, resolves the M74 credential chain (vault →
//! env → gh hosts.yml), prints the redacted status summary, and shows the
//! single re-auth prompt the M74 A2 contract raises for a revoked
//! credential. The network halves (device flow sign-in, `GET /user`
//! verification) are exercised by `braid auth connect` / `braid auth test`
//! and the mock-server tests in `tests/vault_device_flow.rs`.

use anyhow::Result;
use braid_git::vault::{ForgeVault, StoredGithubToken, VaultError};
use braid_platform::secrets::MemorySecretStore;
use std::sync::Arc;

fn main() -> Result<()> {
    let store = Arc::new(MemorySecretStore::default());
    store.set_persistent(true); // Keychain-like on macOS; the demo scripts it.
    let vault =
        ForgeVault::new(Arc::clone(&store) as Arc<dyn braid_platform::secrets::SecretStore>);

    // T1: store a credential under the per-service item.
    let token = StoredGithubToken {
        access_token: "gho_demoToken1234567890".to_string(),
        refresh_token: Some("ghr_demoRefresh1234567890".to_string()),
        expires_at_ms: Some(1_796_371_200_000),
        scopes: vec!["repo".to_string(), "read:org".to_string()],
    };
    vault.store_github_token(&token)?;
    let loaded = vault.github_token().ok().flatten();
    let holds = loaded.map_or_else(String::new, |t| t.summary());
    println!("vault holds: {holds}");
    println!("store persistent: {}", vault.store_is_persistent());

    // The chain: the vault wins over env / gh hosts (M73 T4 underneath).
    let resolved = braid_git::vault::resolve_credential_chain(Some(&vault));
    println!("resolved source: {:?}", resolved.map(|c| c.source));

    // T2/A2: a revoked refresh retires the token and raises the single
    // re-auth prompt (the network error class the vault maps to retirement).
    vault.clear_github_token()?;
    vault.store_github_token(&StoredGithubToken {
        access_token: "gho_expired".to_string(),
        refresh_token: None,
        expires_at_ms: Some(1_000),
        scopes: vec!["repo".to_string()],
    })?;
    // No refresh token → immediate retirement on the next freshness check.
    let outcome = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            // The client is never reached on the no-refresh-token path.
            let client = braid_git::device_flow::DeviceFlowClient::with_base(
                "http://127.0.0.1:1",
                "demo-client",
            );
            vault.ensure_fresh(&client, 2_000).await
        });
    match outcome {
        Ok(None) => println!(
            "expired token without refresh retired; re-auth prompt: {}",
            vault.take_reauth_prompt()
        ),
        Ok(Some(_)) => println!("unexpectedly still fresh"),
        Err(VaultError::Storage(why)) => println!("storage failure: {why}"),
        Err(other) => println!("vault error: {other}"),
    }
    println!("prompt still pending? {}", vault.take_reauth_prompt());

    // T3: redaction — the token never reaches logs or diagnostics.
    println!(
        "redacted: {}",
        braid_git::vault::redact_token("gho_demoToken1234567890")
    );
    println!("Debug: {token:?}");
    println!("summary: {}", token.summary());
    Ok(())
}
