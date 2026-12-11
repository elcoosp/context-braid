//! M136 demo (`docs/milestones/M136.md` T1/T2/T3): drives the Drop
//! authentication seams end to end on the `FakePlatform` — the session
//! registry (mint → validate → relay → consume exactly once), the
//! prompt-credential contract (A1: no vault PAT in the prompt), the
//! immediate revocation (A2) and the hash-only registry canary (A3).
//! Shows why the long-lived credential never leaves the daemon: the wire
//! sees the vault bearer, the agent only ever holds a revocable,
//! single-upload session token.
//!
//! ```sh
//! cargo run -p braid-daemon --example drop_session_auth_demo
//! ```

use braid_daemon::drop_auth::{
    DropSessionRegistry, DropSessionScope, DropUploadSink, GitHubReleaseUploadSink, relay_upload,
};
use braid_daemon::drop_transport::{DropHttp, DropHttpResponse};
use braid_platform::secrets::{MemorySecretStore, SecretStore};
use std::sync::Arc;

const VAULT_PAT: &str = "ghp_demo_long_lived_pat_000000";

/// A canned transport HTTP seam capturing the Authorization header.
struct DemoHttp {
    bearer: std::sync::Mutex<Option<String>>,
}

#[async_trait::async_trait]
impl DropHttp for DemoHttp {
    async fn request(
        &self,
        _method: &str,
        _url: &str,
        headers: &[(String, String)],
        _body: Option<Vec<u8>>,
    ) -> anyhow::Result<DropHttpResponse> {
        if let Some((_, value)) = headers.iter().find(|(name, _)| name == "Authorization") {
            *self
                .bearer
                .lock()
                .map_err(|err| anyhow::anyhow!("demo http: {err}"))? = Some(value.clone());
        }
        Ok(DropHttpResponse {
            status: 201,
            headers: Vec::new(),
            body: br#"{"id":9}"#.to_vec(),
        })
    }
}

fn main() {
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| format!("demo runtime: {err}"))
        .and_then(|runtime| {
            runtime
                .block_on(run())
                .map_err(|err| format!("demo failed: {err}"))
        });
    if let Err(err) = result {
        eprintln!("demo failed: {err}");
        std::process::exit(1);
    }
}

async fn run() -> anyhow::Result<()> {
    println!(
        "M136 Drop Inbox authentication hardening — session upload tokens (no network, INV-08)\n"
    );

    let store = Arc::new(MemorySecretStore::default());
    store.set_persistent(true);
    let registry = DropSessionRegistry::new(store.clone());
    let scope = DropSessionScope {
        repo: "elcoosp/agent-drops".into(),
        release_id: 42,
    };

    // A1: the prompt credential is a scoped, ≤ 8 h session token — the
    // minting seam never sees the vault PAT.
    let now = 1_000_000_u64;
    let token = braid_daemon::drop_auth::prompt_credential(&registry, scope.clone(), now)?;
    println!(
        "A1 minted: {}\nA1 the vault PAT is not the prompt credential: {}",
        token.summary(),
        token.secret != VAULT_PAT
    );

    // A3: the persisted registry document is hash-only.
    let doc = String::from_utf8_lossy(
        &store
            .get(
                braid_git::vault::DROP_SERVICE,
                braid_daemon::drop_auth::SESSION_REGISTRY_ACCOUNT,
            )
            .map_err(|err| anyhow::anyhow!("registry read: {err}"))?
            .unwrap_or_default(),
    )
    .into_owned();
    println!(
        "A3 registry document is hash-only: {}",
        !doc.contains(&token.secret)
    );

    // The enforcement point: validate → relay with the vault bearer →
    // consume exactly once (INV-14).
    let http = Arc::new(DemoHttp {
        bearer: std::sync::Mutex::new(None),
    });
    let github = GitHubReleaseUploadSink::new(
        http.clone(),
        scope.repo.as_str(),
        scope.release_id,
        VAULT_PAT.into(),
    );
    let asset = relay_upload(
        &registry,
        &github as &dyn DropUploadSink,
        &token.id,
        &token.secret,
        now + 500,
        "project--20261210-120000.zip",
        b"archive-bytes".to_vec(),
    )
    .await?;
    let wire_bearer = http
        .bearer
        .lock()
        .map_err(|err| anyhow::anyhow!("demo http: {err}"))?
        .clone()
        .unwrap_or_default();
    println!(
        "relay: uploaded {} (asset {}) — wire bearer is the vault credential: {}, wire carries the session secret: {}",
        asset.name,
        asset.asset_id,
        wire_bearer == format!("Bearer {VAULT_PAT}"),
        wire_bearer.contains(&token.secret)
    );

    // INV-14: a replay of the consumed session is refused.
    let replay = relay_upload(
        &registry,
        &github as &dyn DropUploadSink,
        &token.id,
        &token.secret,
        now + 1_500,
        "project--again.zip",
        b"archive-bytes".to_vec(),
    )
    .await;
    println!("INV-14 replay refused: {}", replay.is_err());

    // A2: a second outstanding session stops validating immediately on
    // revocation — `braid drop revoke` is the UI surface.
    let other = registry.mint(scope, now, 60_000)?;
    let revoked = registry.revoke_all()?;
    println!(
        "A2 revoked {revoked} outstanding session(s); validation now fails: {}",
        registry
            .validate(&other.id, &other.secret, now + 2_000)
            .is_err()
    );
    Ok(())
}
