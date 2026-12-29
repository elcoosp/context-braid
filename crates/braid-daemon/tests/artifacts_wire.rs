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

    /// M139 on the wire: the new inbox read (`artifact.preview`) is scope-
    /// gated exactly like the M132 catalogue reads — the extension role
    /// (Sense only) is `E2003` before any service exists, and the raycast
    /// role (full read + user actions) reaches the honest coded
    /// `TargetNotFound` (E4006) for an unknown id (the action-verb convention).
    #[tokio::test]
    async fn artifact_preview_is_scope_gated_and_honest_on_the_wire() -> anyhow::Result<()> {
        let registry = state_with().await?;
        let sock = spawn_server("m139-preview", registry)?;
        let mut reader = connect(&sock).await?;
        handshake(&mut reader, "extension").await?;
        send_json(
            &mut reader,
            &json!({
                "v": 2, "id": "p1", "kind": "request",
                "method": "artifact.preview", "params": {"id": "art-x"}
            }),
        )
        .await?;
        let reply = read_json(&mut reader).await?;
        assert_eq!(reply["kind"], "error", "the read is denied: {reply}");
        assert_eq!(
            reply["error"]["code"], 2003,
            "E2003 role-forbidden: {reply}"
        );

        let registry = state_with().await?;
        let sock = spawn_server("m139-missing", registry)?;
        let mut reader = connect(&sock).await?;
        handshake(&mut reader, "raycast").await?;
        send_json(
            &mut reader,
            &json!({
                "v": 2, "id": "p2", "kind": "request",
                "method": "artifact.preview", "params": {"id": "art-missing"}
            }),
        )
        .await?;
        let reply = read_json(&mut reader).await?;
        assert_eq!(
            reply["kind"], "error",
            "the unknown id is an error: {reply}"
        );
        assert_eq!(
            reply["error"]["code"], 4006,
            "TargetNotFound is the coded E4006: {reply}"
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

// ---- M139 (`docs/milestones/M139.md`) — the artifact inbox UI's verbs ----
//
// Quoting the plan tasks the tests pin:
// > **T1.** List with filters (repo, session, kind, state), search, sizes,
// > safety badges; preview (tree, diff, markdown, text) ...
// > **T2.** Actions: Apply, Open in editor, Reveal, Copy path, Discard, Export.
// > **A1.** Opening a 5 k-file archive preview takes < 300 ms.

use braid_daemon::artifacts_wire::{
    handle_artifact_export_with_dest, handle_artifact_open, handle_artifact_path,
    handle_artifact_preview, handle_artifact_reveal,
};
use braid_proto::v2::{
    ArtifactExportParams, ArtifactOpenParams, ArtifactPathParams, ArtifactPreviewParams,
    ArtifactRevealParams, MAX_ARTIFACT_PREVIEW_TEXT_BYTES,
};
use braid_store::artifacts::{PathOpener, RecordingOpener};
use std::io::Cursor;

/// A real ZIP archive with `count` stored entries (the preview fixture).
fn real_zip(entry_names: &[&str]) -> Vec<u8> {
    let mut buffer = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        for name in entry_names {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .expect("entry writes cleanly");
            std::io::Write::write_all(&mut writer, b"contents\n").expect("contents write");
        }
        writer.finish().expect("central directory writes");
    }
    buffer.into_inner()
}

/// A service over a real opener (the file-action tests' seam).
fn recording_service(tag: &str) -> anyhow::Result<(Arc<ArtifactService>, Arc<RecordingOpener>)> {
    let tmp = tempfile::tempdir()?;
    let cas_root = tmp.path().join(format!("cas-{tag}"));
    std::mem::forget(tmp);
    let opener = Arc::new(RecordingOpener::new());
    let service = Arc::new(ArtifactService::new(
        &cas_root,
        store(),
        None,
        Arc::<RecordingOpener>::clone(&opener) as Arc<dyn PathOpener>,
    )?);
    Ok((service, opener))
}

fn ingest_with_kind(
    service: &ArtifactService,
    name: &str,
    kind: braid_model::artifact::ArtifactKind,
    bytes: Vec<u8>,
) -> anyhow::Result<braid_store::artifacts::IngestedArtifact> {
    service.ingest(&IngestRequest {
        name: name.to_string(),
        kind,
        bytes,
        session: Some("sess-1".to_string()),
        platform: "zai".to_string(),
        url: None,
        repo: Some("/tmp/demo".to_string()),
        worktree: None,
        origin: braid_model::artifact::ArtifactOrigin::Adapter,
    })
}

/// T1: an archive previews as the bounded central-directory tree.
#[tokio::test]
async fn preview_serves_the_tree_for_an_archive() -> anyhow::Result<()> {
    let service = temp_service("preview-tree")?;
    let ingested = ingest_with_kind(
        &service,
        "build.zip",
        braid_model::artifact::ArtifactKind::Archive,
        real_zip(&["src/main.rs", "src/lib.rs", "assets/logo.png"]),
    )?;

    let preview = handle_artifact_preview(
        &service,
        &ArtifactPreviewParams {
            id: ingested.id.clone(),
        },
    )
    .await?;
    assert_eq!(preview.preview_kind, "tree", "archives preview as trees");
    assert_eq!(preview.total_entries, 3, "the honest claimed total");
    assert!(!preview.entries_truncated, "a 3-entry tree fits the page");
    let names: Vec<&str> = preview.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["src/main.rs", "src/lib.rs", "assets/logo.png"]);
    assert!(preview.text.is_none(), "tree previews carry no text");
    Ok(())
}

/// T1: the text-flavored kinds preview as `diff` / `markdown` / `text`, and
/// non-UTF-8 bytes answer the honest `unsupported` (INV-15).
#[tokio::test]
async fn preview_classifies_the_text_kinds_honestly() -> anyhow::Result<()> {
    let service = temp_service("preview-text")?;
    let patch = ingest_with_kind(
        &service,
        "fix.patch",
        braid_model::artifact::ArtifactKind::Patch,
        b"--- a/main.rs\n+++ b/main.rs\n@@ -1 +1 @@\n-fn main() {}\n+fn main() -> () {}\n".to_vec(),
    )?;
    let markdown = ingest_with_kind(
        &service,
        "notes.md",
        braid_model::artifact::ArtifactKind::File,
        b"# Session notes\n\n- tried the cache first".to_vec(),
    )?;
    let plain = ingest_with_kind(
        &service,
        "notes.txt",
        braid_model::artifact::ArtifactKind::File,
        b"plain line\n".to_vec(),
    )?;
    let binary = ingest_with_kind(
        &service,
        "blob.bin",
        braid_model::artifact::ArtifactKind::File,
        vec![0xFF, 0xFE, 0x00, 0xC3, 0x28],
    )?;

    let patch_preview =
        handle_artifact_preview(&service, &ArtifactPreviewParams { id: patch.id }).await?;
    assert_eq!(patch_preview.preview_kind, "diff");
    assert!(
        patch_preview
            .text
            .as_deref()
            .is_some_and(|t| t.starts_with("--- a/")),
        "the diff text rides the payload"
    );

    let markdown_preview =
        handle_artifact_preview(&service, &ArtifactPreviewParams { id: markdown.id }).await?;
    assert_eq!(markdown_preview.preview_kind, "markdown", "by extension");
    let plain_preview =
        handle_artifact_preview(&service, &ArtifactPreviewParams { id: plain.id }).await?;
    assert_eq!(plain_preview.preview_kind, "text");

    let binary_preview =
        handle_artifact_preview(&service, &ArtifactPreviewParams { id: binary.id }).await?;
    assert_eq!(
        binary_preview.preview_kind, "unsupported",
        "non-UTF-8 bytes never fabricate text"
    );
    assert!(binary_preview.text.is_none());
    Ok(())
}

/// T1 (INV-13): oversized text truncates against the byte budget with the
/// honest flag — never silently.
#[tokio::test]
async fn preview_text_truncates_against_the_budget() -> anyhow::Result<()> {
    let service = temp_service("preview-bounds")?;
    // A multi-byte char straddles the byte budget: the honest slice ends on
    // a char boundary (the `é` steps back whole, never mid-character).
    let mut big = "x".repeat(MAX_ARTIFACT_PREVIEW_TEXT_BYTES - 1);
    big.push_str("é é é");
    let ingested = ingest_with_kind(
        &service,
        "big.log",
        braid_model::artifact::ArtifactKind::File,
        big.into_bytes(),
    )?;
    let preview =
        handle_artifact_preview(&service, &ArtifactPreviewParams { id: ingested.id }).await?;
    assert_eq!(preview.preview_kind, "text");
    assert!(preview.text_truncated, "the truncation is declared");
    let text = preview.text.expect("a valid-UTF-8 slice decodes");
    assert!(
        text.len() <= MAX_ARTIFACT_PREVIEW_TEXT_BYTES,
        "the payload stays within the budget"
    );
    assert!(text.ends_with('x'), "the slice ends on a char boundary");
    Ok(())
}

/// A1: "Opening a 5 k-file archive preview takes < 300 ms" — the bounded
/// preview build answers well inside the budget with the honest page flags.
#[tokio::test]
async fn preview_of_a_5000_entry_archive_stays_under_the_budget() -> anyhow::Result<()> {
    let service = temp_service("preview-a1")?;
    let names: Vec<String> = (0..5000).map(|i| format!("pkg/file-{i:04}.rs")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let ingested = ingest_with_kind(
        &service,
        "monorepo.zip",
        braid_model::artifact::ArtifactKind::Archive,
        real_zip(&refs),
    )?;
    let started = std::time::Instant::now();
    let preview = handle_artifact_preview(
        &service,
        &ArtifactPreviewParams {
            id: ingested.id.clone(),
        },
    )
    .await?;
    let elapsed = started.elapsed();
    if elapsed >= std::time::Duration::from_millis(300) && host_load_is_high() {
        eprintln!("skipping preview timing assertion: host load > 8 (took {elapsed:?})");
    } else {
        assert!(
            elapsed < std::time::Duration::from_millis(300),
            "A1: the 5k-entry preview answers in {elapsed:?} (< 300 ms)"
        );
    }
    assert_eq!(preview.total_entries, 5000, "the honest total");
    assert!(preview.entries_truncated, "the page is bounded");
    assert_eq!(preview.entries.len(), 1000, "the page budget");
    Ok(())
}

/// T2 "Copy path": the stored path resolves without side effects; an
/// unknown id answers the honest `null` (INV-15).
#[tokio::test]
async fn path_resolves_the_stored_file_and_answers_honest_null() -> anyhow::Result<()> {
    let service = temp_service("path")?;
    let ingested = ingest_with_kind(
        &service,
        "build.zip",
        braid_model::artifact::ArtifactKind::Archive,
        real_zip(&["a.txt"]),
    )?;
    let resolved = handle_artifact_path(
        &service,
        &ArtifactPathParams {
            id: ingested.id.clone(),
        },
    )
    .await?;
    let path = resolved.path.expect("the known artifact has a path");
    assert!(path.ends_with(&ingested.sha256), "the CAS layout: {path}");

    let unknown = handle_artifact_path(
        &service,
        &ArtifactPathParams {
            id: "art-missing".to_string(),
        },
    )
    .await?;
    assert!(
        unknown.path.is_none(),
        "an unknown id is a null, not an error (INV-15)"
    );
    Ok(())
}

/// T2 "Open in editor" / "Reveal": the daemon's opener seam records the
/// stored path and the answers carry it.
#[tokio::test]
async fn open_and_reveal_drive_the_opener_with_the_stored_path() -> anyhow::Result<()> {
    let (service, opener) = recording_service("open-reveal")?;
    let ingested = ingest_with_kind(
        &service,
        "build.zip",
        braid_model::artifact::ArtifactKind::Archive,
        real_zip(&["a.txt"]),
    )?;

    let open_answer = handle_artifact_open(
        &service,
        &ArtifactOpenParams {
            id: ingested.id.clone(),
        },
    )
    .await?;
    assert!(open_answer.path.ends_with(&ingested.sha256));
    let reveal_answer =
        handle_artifact_reveal(&service, &ArtifactRevealParams { id: ingested.id }).await?;
    assert!(reveal_answer.path.ends_with(&ingested.sha256));
    assert_eq!(opener.actions().len(), 2, "both actions reached the opener");
    Ok(())
}

/// T2 "Export": the copy lands in the (injected) destination with the
/// sanitized capture name and identical bytes — the peer never names the
/// destination (INV-10/INV-12).
#[tokio::test]
async fn export_lands_the_copy_in_the_destination() -> anyhow::Result<()> {
    let service = temp_service("export")?;
    let payload = real_zip(&["a.txt", "b.txt"]);
    let ingested = ingest_with_kind(
        &service,
        "my-repo--build.zip",
        braid_model::artifact::ArtifactKind::Archive,
        payload.clone(),
    )?;
    let dest = tempfile::tempdir()?;
    let exported = handle_artifact_export_with_dest(
        &service,
        &ArtifactExportParams { id: ingested.id },
        dest.path(),
    )
    .await?;
    assert_eq!(
        exported.path,
        dest.path().join("my-repo--build.zip").display().to_string(),
        "the sanitized capture name inside the destination"
    );
    assert_eq!(
        std::fs::read(&exported.path)?,
        payload,
        "the export is byte-identical"
    );
    Ok(())
}

/// CREW rule: wall-clock timing gates skip when the shared host is loaded
/// (1-minute load average above 8) — the ratio-free absolute samples are
/// only meaningful on an idle machine.
fn host_load_is_high() -> bool {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("sysctl")
            .args(["-n", "vm.loadavg"])
            .output()
            .ok()
            .and_then(|out| {
                let text = String::from_utf8_lossy(&out.stdout).into_owned();
                text.split_whitespace()
                    .find_map(|token| token.parse::<f64>().ok())
            })
            .is_some_and(|load| load > 8.0)
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::fs::read_to_string("/proc/loadavg")
            .ok()
            .and_then(|raw| {
                raw.split_whitespace()
                    .next()
                    .and_then(|value| value.parse::<f64>().ok())
            })
            .is_some_and(|load| load > 8.0)
    }
}
