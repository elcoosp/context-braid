//! The `artifact.*` wire methods (M132, `docs/milestones/M132.md`): the
//! protocol surface M131 deferred to this milestone —
//!
//! > "the protocol `artifact.*` wire methods land with M132 (the browser
//! > capture milestone) — the M131 APIs are the in-process surface those
//! > methods serve." (`docs/milestones/M131.md`, Completion notes)
//!
//! The browser capture pipeline lands artifacts through the M131
//! [`braid_store::artifacts::ArtifactService`] (the extension's capture
//! queue, the Drop Inbox sink and the `artifact.zip_fetch` transport all
//! sink there); the wire methods expose the honest catalogue reads and the
//! user-action discard to every local client (Raycast/CLI/app, M9 scopes).
//!
//! M132 T4 is the reporting contract the reads serve: "Report capture
//! results as events with reasons for skips (dedupe, baseline, disabled)" —
//! the ledger the `capture_report` IPC records is what `artifact.list`
//! shows. The service rides a temp root + the in-memory store (M24
//! discipline — deterministic, no network, no sleeps).

use braid_daemon::artifacts_wire::{
    handle_artifact_apply, handle_artifact_discard, handle_artifact_get, handle_artifact_list,
};
use braid_proto::error_codes::{CodedError, ErrorCode};
use braid_proto::v2::{
    ArtifactApplyParams, ArtifactDiscardParams, ArtifactGetParams, ArtifactListParams,
    MAX_ARTIFACT_LIST_LIMIT, MAX_ARTIFACT_WIRE_FIELD_LEN,
};
use braid_store::artifacts::{ArtifactService, IngestRequest, NoopOpener};
use braid_store::{BraidStore, InMemoryStore};
use std::sync::{Arc, Mutex};

/// A bounded ZIP capture (the pipeline's dominant kind).
fn zip_bytes(seed: u8) -> Vec<u8> {
    let mut bytes = vec![b'P', b'K', 0x03, 0x04];
    bytes.extend(std::iter::repeat_n(seed, 256));
    bytes
}

fn ingest_request(name: &str, seed: u8) -> IngestRequest {
    IngestRequest {
        name: name.to_string(),
        kind: braid_model::artifact::ArtifactKind::Archive,
        bytes: zip_bytes(seed),
        session: Some("sess-1".to_string()),
        platform: "zai".to_string(),
        url: Some(format!("https://chat.z.ai/api/files/{name}")),
        repo: None,
        worktree: None,
        origin: braid_model::artifact::ArtifactOrigin::Adapter,
    }
}

fn store() -> Arc<Mutex<Box<dyn BraidStore>>> {
    Arc::new(Mutex::new(Box::new(InMemoryStore::new())))
}

fn temp_service(tag: &str) -> anyhow::Result<Arc<ArtifactService>> {
    let tmp = tempfile::tempdir()?;
    let cas_root = tmp.path().join(format!("cas-{tag}"));
    // The tempdir outlives the assertions below only within the test; the
    // service keeps the paths it needs and the test drops it last.
    std::mem::forget(tmp);
    Ok(Arc::new(ArtifactService::new(
        &cas_root,
        store(),
        None,
        Arc::new(NoopOpener),
    )?))
}

// The catalogue read: `artifact.list` returns the ingested captures with
// their full metadata documents (the M131 surface, verbatim on the wire).
#[tokio::test]
async fn artifact_list_returns_the_captured_artifacts() -> anyhow::Result<()> {
    let service = temp_service("list")?;
    let first = service.ingest(&ingest_request("build.zip", 1))?;
    let second = service.ingest(&ingest_request("report.zip", 2))?;

    let result = handle_artifact_list(&service, &ArtifactListParams { limit: Some(10) }).await?;
    let ids: Vec<&str> = result.artifacts.iter().map(|a| a.id.as_str()).collect();
    assert!(ids.contains(&first.id.as_str()), "first capture listed");
    assert!(ids.contains(&second.id.as_str()), "second capture listed");
    // The documents are the M131 metadata records (kind + provenance ride
    // along; no blob bytes — content stays in the CAS, INV-11).
    let listed = result
        .artifacts
        .iter()
        .find(|a| a.id == first.id)
        .ok_or_else(|| anyhow::anyhow!("the first capture is listed with its document"))?;
    assert_eq!(listed.kind, braid_model::artifact::ArtifactKind::Archive);
    assert_eq!(listed.source.platform, "zai");
    Ok(())
}

// The read honours the INV-13 page bound: a limit past the budget is the
// coded `E3004` validation error (REQ-022: params validated before side
// effects), never a silent clamp.
#[tokio::test]
async fn artifact_list_rejects_an_oversized_limit_with_the_coded_error() -> anyhow::Result<()> {
    let service = temp_service("limit")?;
    let err = handle_artifact_list(
        &service,
        &ArtifactListParams {
            limit: Some(MAX_ARTIFACT_LIST_LIMIT + 1),
        },
    )
    .await
    .expect_err("an oversized limit is rejected");
    let coded = err
        .downcast_ref::<CodedError>()
        .ok_or_else(|| anyhow::anyhow!("the rejection is the coded E3004 error"))?;
    assert_eq!(coded.code.code(), ErrorCode::ParamsInvalid.code());
    Ok(())
}

// The honest single read (INV-15): a known id returns the document, an
// unknown id answers `artifact: null` — never a fabricated record and never
// a connection error.
#[tokio::test]
async fn artifact_get_answers_the_document_or_honest_null() -> anyhow::Result<()> {
    let service = temp_service("get")?;
    let ingested = service.ingest(&ingest_request("patch-notes.zip", 3))?;

    let found = handle_artifact_get(
        &service,
        &ArtifactGetParams {
            id: ingested.id.clone(),
        },
    )
    .await?
    .artifact
    .ok_or_else(|| anyhow::anyhow!("the ingested id answers the document"))?;
    assert_eq!(found.id, ingested.id);

    let missing = handle_artifact_get(
        &service,
        &ArtifactGetParams {
            id: "art-does-not-exist".to_string(),
        },
    )
    .await?;
    assert!(
        missing.artifact.is_none(),
        "unknown id answers honestly null"
    );
    Ok(())
}

// The user action (M9 Act scope on the wire): discard moves the lifecycle
// state and reports it; a re-discard is the idempotent no-op that still
// reports the artifact as discarded (INV-14 — retries never duplicate side
// effects), and an unknown id is honestly `false`.
#[tokio::test]
async fn artifact_discard_moves_the_state_and_reports_idempotently() -> anyhow::Result<()> {
    let service = temp_service("discard")?;
    let ingested = service.ingest(&ingest_request("to-discard.zip", 4))?;

    let first = handle_artifact_discard(
        &service,
        &ArtifactDiscardParams {
            id: ingested.id.clone(),
        },
    )
    .await?;
    assert!(first.discarded, "the first discard reports success");
    let moved = service
        .get(&ingested.id)?
        .ok_or_else(|| anyhow::anyhow!("the row stays after discard (retention owns deletes)"))?;
    assert_eq!(moved.state, braid_model::artifact::ArtifactState::Discarded);

    let second =
        handle_artifact_discard(&service, &ArtifactDiscardParams { id: ingested.id }).await?;
    assert!(
        second.discarded,
        "the idempotent re-discard still reports the artifact discarded"
    );

    let unknown = handle_artifact_discard(
        &service,
        &ArtifactDiscardParams {
            id: "art-does-not-exist".to_string(),
        },
    )
    .await?;
    assert!(!unknown.discarded, "an unknown id reports honestly false");
    Ok(())
}

// INV-10: the untrusted peer id is size-bounded — an oversized id is the
// coded validation error, rejected before any store touch.
#[tokio::test]
async fn artifact_ids_past_the_field_budget_are_rejected_with_the_coded_error() -> anyhow::Result<()>
{
    let service = temp_service("bounds")?;
    let oversized = "a".repeat(MAX_ARTIFACT_WIRE_FIELD_LEN + 1);
    for err in [
        handle_artifact_get(
            &service,
            &ArtifactGetParams {
                id: oversized.clone(),
            },
        )
        .await
        .expect_err("an oversized get id is rejected"),
        handle_artifact_discard(&service, &ArtifactDiscardParams { id: oversized })
            .await
            .expect_err("an oversized discard id is rejected"),
    ] {
        let coded = err
            .downcast_ref::<CodedError>()
            .ok_or_else(|| anyhow::anyhow!("the rejection is the coded E3004 error"))?;
        assert_eq!(coded.code.code(), ErrorCode::ParamsInvalid.code());
    }
    Ok(())
}

// ---- Wire-level conformance (the socket path; no filesystem touch — the
// ---- capability gate and the params validation both run before the
// ---- service provider is ever consulted) ----

mod wire {
    use braid_daemon::{Daemon, RegistryHandle, SessionConfig, server::serve_with_session_config};
    use braid_model::BraidConfig;
    use braid_platform::FakePlatform;
    use serde_json::{Value, json};
    use std::path::{Path, PathBuf};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{UnixListener, UnixStream};
    use tokio::sync::broadcast;

    async fn state_with() -> anyhow::Result<RegistryHandle> {
        let (tx, _) = broadcast::channel(16);
        Ok(
            Daemon::start(BraidConfig::default(), tx, FakePlatform::new().handles())
                .await?
                .registry,
        )
    }

    fn spawn_server(tag: &str, registry: RegistryHandle) -> anyhow::Result<PathBuf> {
        let dir =
            std::env::temp_dir().join(format!("braid-m132-wire-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let sock = dir.join("braid.sock");
        let listener = UnixListener::bind(&sock)?;
        tokio::spawn(async move {
            let _ = serve_with_session_config(listener, registry, SessionConfig::default()).await;
        });
        Ok(sock)
    }

    async fn connect(sock: &Path) -> anyhow::Result<BufReader<UnixStream>> {
        Ok(BufReader::new(UnixStream::connect(sock).await?))
    }

    async fn send_json(reader: &mut BufReader<UnixStream>, envelope: &Value) -> anyhow::Result<()> {
        let stream = reader.get_mut();
        stream.write_all(envelope.to_string().as_bytes()).await?;
        stream.write_all(b"\n").await?;
        stream.flush().await?;
        Ok(())
    }

    async fn read_json(reader: &mut BufReader<UnixStream>) -> anyhow::Result<Value> {
        let mut line = String::new();
        reader.read_line(&mut line).await?;
        if line.trim().is_empty() {
            anyhow::bail!("connection closed before a reply arrived");
        }
        Ok(serde_json::from_str(line.trim())?)
    }

    async fn handshake(reader: &mut BufReader<UnixStream>, role: &str) -> anyhow::Result<()> {
        send_json(
            reader,
            &json!({
                "v": 2,
                "id": "h0",
                "kind": "request",
                "method": "session.open",
                "params": {"role": role, "client_version": "0.4.0", "accept": ["v2"]}
            }),
        )
        .await?;
        let reply = read_json(reader).await?;
        assert_eq!(reply["kind"], "response", "handshake must respond: {reply}");
        Ok(())
    }

    /// The M9 scope matrix on the new methods: the extension role holds
    /// Sense only, so the artifact catalogue reads are `E2003` for it —
    /// the gate runs before any handler (and before the service exists).
    #[tokio::test]
    async fn artifact_reads_are_denied_to_the_extension_role_with_e2003() -> anyhow::Result<()> {
        let registry = state_with().await?;
        let sock = spawn_server("role", registry)?;
        let mut reader = connect(&sock).await?;
        handshake(&mut reader, "extension").await?;
        send_json(
            &mut reader,
            &json!({
                "v": 2, "id": "a1", "kind": "request",
                "method": "artifact.list", "params": {}
            }),
        )
        .await?;
        let reply = read_json(&mut reader).await?;
        assert_eq!(reply["kind"], "error", "the read is denied: {reply}");
        assert_eq!(
            reply["error"]["code"], 2003,
            "E2003 role-forbidden: {reply}"
        );
        Ok(())
    }

    /// REQ-022 on the wire: the params validation (the INV-13 page budget)
    /// answers the coded `E3004` envelope before any service is built — the
    /// fresh-store read is never reached for a rejected request.
    #[tokio::test]
    async fn artifact_list_answers_e3004_for_an_oversized_limit_on_the_wire() -> anyhow::Result<()>
    {
        let registry = state_with().await?;
        let sock = spawn_server("bounds", registry)?;
        let mut reader = connect(&sock).await?;
        handshake(&mut reader, "raycast").await?;
        send_json(
            &mut reader,
            &json!({
                "v": 2, "id": "a2", "kind": "request",
                "method": "artifact.list", "params": {"limit": 4_294_967_295u64}
            }),
        )
        .await?;
        let reply = read_json(&mut reader).await?;
        assert_eq!(
            reply["kind"], "error",
            "the oversized page is rejected: {reply}"
        );
        assert_eq!(
            reply["error"]["code"], 3004,
            "E3004 params-invalid: {reply}"
        );
        Ok(())
    }
}

// M95 T2 (`docs/milestones/M95.md`) — the detail view's "apply artifact"
// action over the protocol: the M140 pipeline drives through
// `handle_artifact_apply` exactly like the CLI verb does, INV-12's dry
// run writes nothing, and the durable mapping records the applied branch.
//
// Quoting the plan task:
// > **T2.** Actions: focus, open editor/terminal, create worktree, apply
// > artifact, mute, archive, copy context pack.

/// Creates a committed repository under `dir` (the M140 fixture pattern).
fn init_repo(dir: &std::path::Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("seed.txt"), "seed\n")?;
    let git = |args: &[&str]| -> anyhow::Result<String> {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()?;
        anyhow::ensure!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    };
    git(&["init", "-b", "main"])?;
    git(&["config", "user.email", "ci@contextbraid.dev"])?;
    git(&["config", "user.name", "CI"])?;
    git(&["add", "."])?;
    git(&["commit", "-m", "feat: seed"])?;
    Ok(())
}

fn file_ingest(name: &str, body: &[u8]) -> IngestRequest {
    IngestRequest {
        name: name.to_string(),
        kind: braid_model::artifact::ArtifactKind::File,
        bytes: body.to_vec(),
        session: Some("sess-9".to_string()),
        platform: "zai".to_string(),
        url: None,
        repo: None,
        worktree: None,
        origin: braid_model::artifact::ArtifactOrigin::Adapter,
    }
}

#[tokio::test]
async fn apply_dry_run_previews_without_writing() -> anyhow::Result<()> {
    let service = temp_service("apply-dry")?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let ingested = service.ingest(&file_ingest("config.toml", b"[daemon]\nmode = \"demo\"\n"))?;

    let result = handle_artifact_apply(
        &service,
        &ArtifactApplyParams {
            id: ingested.id.clone(),
            repo_path: repo.path().display().to_string(),
            mode: "overlay".to_string(),
            dry_run: true,
            confirm_sensitive: false,
            confirm_pipeline_critical: false,
        },
    )
    .await?;
    assert!(!result.applied, "INV-12: the dry run writes nothing");
    assert_eq!(result.plan.len(), 1, "the plan previews the one file");
    assert_eq!(result.plan[0].path, "config.toml");
    assert!(result.branch.is_none() && result.worktree_path.is_none());
    assert!(
        service.apply_record(&ingested.id)?.is_none(),
        "no mapping records before the real apply"
    );
    Ok(())
}

#[tokio::test]
async fn apply_lands_the_isolated_worktree_and_records_the_mapping() -> anyhow::Result<()> {
    let service = temp_service("apply-real")?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let ingested = service.ingest(&file_ingest("config.toml", b"[daemon]\nmode = \"demo\"\n"))?;

    let result = handle_artifact_apply(
        &service,
        &ArtifactApplyParams {
            id: ingested.id.clone(),
            repo_path: repo.path().display().to_string(),
            mode: "overlay".to_string(),
            dry_run: false,
            confirm_sensitive: false,
            confirm_pipeline_critical: false,
        },
    )
    .await?;
    assert!(result.applied, "the real apply lands");
    let branch = result.branch.expect("the isolated branch");
    assert!(
        branch.starts_with("braid/sess-9/"),
        "the M140 branch grammar (braid/<session>/<short>): {branch}"
    );
    let worktree = result.worktree_path.expect("the isolated worktree");
    assert!(
        std::path::Path::new(&worktree).join("config.toml").exists(),
        "the artifact bytes landed in the worktree"
    );
    let mapping = service.apply_record(&ingested.id)?;
    let mapping = mapping.expect("the durable mapping records");
    assert_eq!(mapping.branch, branch);
    assert_eq!(mapping.worktree, worktree);
    Ok(())
}

#[tokio::test]
async fn apply_unknown_artifact_answers_honestly() -> anyhow::Result<()> {
    let service = temp_service("apply-missing")?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let result = handle_artifact_apply(
        &service,
        &ArtifactApplyParams {
            id: "art-does-not-exist".to_string(),
            repo_path: repo.path().display().to_string(),
            mode: "overlay".to_string(),
            dry_run: false,
            confirm_sensitive: false,
            confirm_pipeline_critical: false,
        },
    )
    .await;
    assert!(result.is_err(), "an unknown artifact is an honest error");
    Ok(())
}
