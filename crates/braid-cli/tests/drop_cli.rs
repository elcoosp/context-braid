//! `braid drop` (M136 T1/T3, `docs/milestones/M136.md`) — the CLI surface
//! over the session-upload seam, driven against the fakes (M24
//! discipline: deterministic, no network).
//!
//! The first failing test encodes the plan's acceptance criterion:
//!
//! > **A2.** Revoking from the UI invalidates outstanding prompts within
//! > 1 minute.
//!
//! `braid drop sessions` / `braid drop revoke` are the UI the criterion
//! names; the upload relay's enforcement-point e2e lives on the daemon
//! side (`tests/drop_session_auth.rs`) and the prompt→upload round trip
//! is the M137 demo (`examples/drop_prompt_demo.rs`).

use braid_cli::cli_drop::{DropArgs, DropContext, DropSubcommand, run_drop};
use braid_daemon::drop_auth::{DropSessionRegistry, DropSessionScope};
use braid_daemon::drop_transport::{DropHttp, DropHttpResponse, DropSettings};
use braid_platform::secrets::MemorySecretStore;
use std::path::PathBuf;
use std::sync::Arc;

fn context_with(settings: Option<DropSettings>) -> (Arc<MemorySecretStore>, DropContext) {
    let store = Arc::new(MemorySecretStore::default());
    store.set_persistent(true);
    (
        store.clone(),
        DropContext {
            store,
            settings,
            bearer: Some("ghp_vault_bearer".into()),
            http: Some(Arc::new(CountingHttp)),
        },
    )
}

fn scope() -> DropSessionScope {
    DropSessionScope {
        repo: "elcoosp/agent-drops".into(),
        release_id: 42,
    }
}

/// A canned HTTP seam (the relay's wire is never hit by a real network in
/// tests, INV-08).
struct CountingHttp;

#[async_trait::async_trait]
impl DropHttp for CountingHttp {
    async fn request(
        &self,
        _method: &str,
        _url: &str,
        _headers: &[(String, String)],
        _body: Option<Vec<u8>>,
    ) -> anyhow::Result<DropHttpResponse> {
        Ok(DropHttpResponse {
            status: 201,
            headers: Vec::new(),
            body: br#"{"id":77}"#.to_vec(),
        })
    }
}

/// A2 — `braid drop revoke` (no id) invalidates every outstanding session
/// immediately: the next validation fails (well inside the 1-minute
/// budget).
#[tokio::test]
async fn revoke_all_invalidates_outstanding_sessions_immediately() -> anyhow::Result<()> {
    let (store, context) = context_with(None);
    let registry = DropSessionRegistry::new(store.clone());
    let token = registry.mint(scope(), 2_000, 60_000)?;
    assert!(registry.validate(&token.id, &token.secret, 2_500).is_ok());

    let args = DropArgs {
        command: DropSubcommand::Revoke { id: None },
    };
    run_drop(&args, &context).await?;
    assert!(
        registry.validate(&token.id, &token.secret, 3_000).is_err(),
        "A2: the revoked prompt must stop validating"
    );
    Ok(())
}

/// `braid drop revoke <id>` revokes exactly the named session.
#[tokio::test]
async fn revoke_by_id_leaves_other_sessions_outstanding() -> anyhow::Result<()> {
    let (store, context) = context_with(None);
    let registry = DropSessionRegistry::new(store.clone());
    let a = registry.mint(scope(), 2_000, 60_000)?;
    let b = registry.mint(scope(), 2_100, 60_000)?;

    run_drop(
        &DropArgs {
            command: DropSubcommand::Revoke {
                id: Some(a.id.clone()),
            },
        },
        &context,
    )
    .await?;
    assert!(registry.validate(&a.id, &a.secret, 2_500).is_err());
    assert!(
        registry.validate(&b.id, &b.secret, 2_500).is_ok(),
        "only the named session was revoked"
    );
    Ok(())
}

/// The upload refuses an unconfigured transport honestly *before* it asks
/// for any credential (INV-15) — and the refusal names the fix.
#[tokio::test]
async fn upload_refuses_unconfigured_transports_before_any_credential() -> anyhow::Result<()> {
    let (_store, context) = context_with(None);
    let refused = run_drop(
        &DropArgs {
            command: DropSubcommand::Upload {
                file: PathBuf::from("a.zip"),
                token_stdin: true,
                asset_name: None,
                manifest: None,
            },
        },
        &context,
    )
    .await;
    assert!(refused.is_err(), "no transport configured — refuse");
    Ok(())
}

/// M137 T2/A2 — a tampered manifest is refused before any credential is
/// requested: ingestion rejects uploads whose manifest does not match the
/// configured transport.
#[tokio::test]
async fn upload_refuses_a_tampered_manifest_before_any_credential() -> anyhow::Result<()> {
    use braid_daemon::drop_prompt::{DropPromptManifest, manifest_key};
    let (store, context) = context_with(Some(DropSettings::GitHubRelease {
        repo: "elcoosp/agent-drops".into(),
        release_id: 42,
    }));
    let key = manifest_key(store.as_ref())?;
    let mut manifest = DropPromptManifest::sign(
        &braid_daemon::drop_auth::DropSessionScope {
            repo: "elcoosp/agent-drops".into(),
            release_id: 42,
        },
        1_000,
        60_000,
        &key,
    )?;
    manifest.release_id = 43;
    let refused = run_drop(
        &DropArgs {
            command: DropSubcommand::Upload {
                file: PathBuf::from("a.zip"),
                token_stdin: true,
                asset_name: None,
                manifest: Some(manifest.to_blob()),
            },
        },
        &context,
    )
    .await;
    assert!(
        refused.is_err(),
        "T2: ingestion rejects uploads whose manifest does not match"
    );
    Ok(())
}
