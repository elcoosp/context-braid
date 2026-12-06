//! M66 T3 (`docs/milestones/M66.md`) — the repository catalogue methods on
//! the protocol v2 router: `repo.add`/`repo.remove`/`repo.list`.
//!
//! Split from `protocol_v2_conformance.rs` by the M1 A3 source-file budget;
//! the harness helpers mirror the M7 file (same conventions).

use braid_daemon::{Daemon, RegistryHandle, SessionConfig, server::serve_with_session_config};
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m66-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

async fn state_with() -> anyhow::Result<RegistryHandle> {
    let (tx, _) = broadcast::channel(16);
    Ok(
        Daemon::start(BraidConfig::default(), tx, FakePlatform::new().handles())
            .await?
            .registry,
    )
}

fn spawn_server(tag: &str, registry: RegistryHandle) -> anyhow::Result<PathBuf> {
    let sock = temp_dir(tag)?.join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    tokio::spawn(async move {
        let _ = serve_with_session_config(listener, registry, SessionConfig::default()).await;
    });
    Ok(sock)
}

async fn connect(sock: &Path) -> anyhow::Result<BufReader<UnixStream>> {
    let stream = UnixStream::connect(sock).await?;
    Ok(BufReader::new(stream))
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

async fn handshake(reader: &mut BufReader<UnixStream>) -> anyhow::Result<Value> {
    send_json(
        reader,
        &json!({
            "v": 2, "id": "h0", "kind": "request", "method": "session.open",
            "params": {"role": "raycast", "client_version": "0.4.0", "accept": ["v2"]}
        }),
    )
    .await?;
    let reply = read_json(reader).await?;
    assert_eq!(reply["kind"], "response", "handshake must respond: {reply}");
    Ok(reply["result"].clone())
}

/// Builds one real git repository fixture (`gix::init`) for the catalogue
/// tests — M66 discovery validates `.git` through `gix::discover`, so the
/// fixture must be a usable repository.
fn catalog_repo(tag: &str, name: &str) -> anyhow::Result<PathBuf> {
    let dir = temp_dir(tag)?.join(name);
    std::fs::create_dir_all(&dir)?;
    gix::init(&dir)?;
    Ok(dir)
}

/// M66 A1 — "A new user can add a root from the UI/CLI and see repos
/// immediately": `repo.add` pins a repository outside any configured root,
/// `repo.list` surfaces it immediately, and `repo.remove` unpins it again.
#[tokio::test]
async fn repo_add_list_remove_round_trip_pins_the_catalogue() -> anyhow::Result<()> {
    let repo = catalog_repo("catalog", "pinned-one")?;
    let sock = spawn_server("catalog-rt", state_with().await?)?;
    let mut reader = connect(&sock).await?;
    send_json(
        &mut reader,
        &json!({
            "v": 2, "id": "h0", "kind": "request", "method": "session.open",
            "params": {"role": "cli", "accept": ["v2"]}
        }),
    )
    .await?;
    let _caps = read_json(&mut reader).await?;

    send_json(
        &mut reader,
        &json!({
            "v": 2, "id": "r1", "kind": "request", "method": "repo.add",
            "params": {"path": repo.to_string_lossy()}
        }),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    let result = reply
        .get("result")
        .ok_or_else(|| anyhow::anyhow!("repo.add failed: {reply}"))?;
    assert_eq!(result["pinned"], true, "repo.add pins: {reply}");
    assert_eq!(result["repo_name"], "pinned-one", "display name: {reply}");

    send_json(
        &mut reader,
        &json!({"v": 2, "id": "r2", "kind": "request", "method": "repo.list", "params": {}}),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    let repos = reply["result"]["repos"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("repo.list failed: {reply}"))?;
    let mine = repos
        .iter()
        .find(|r| r["name"] == "pinned-one")
        .ok_or_else(|| anyhow::anyhow!("pinned repo missing from the catalogue: {reply}"))?;
    assert_eq!(mine["pinned"], true, "pinned flag travels: {reply}");

    for (id, expected) in [("r3", true), ("r4", false)] {
        send_json(
            &mut reader,
            &json!({
                "v": 2, "id": id, "kind": "request", "method": "repo.remove",
                "params": {"path": repo.to_string_lossy()}
            }),
        )
        .await?;
        let reply = read_json(&mut reader).await?;
        assert_eq!(
            reply["result"]["removed"], expected,
            "repo.remove #{id}: {reply}"
        );
    }
    Ok(())
}

/// M66 T3 + M9 T3: the `extension` role holds only `Sense` — catalogue
/// mutations are user actions and are refused with `E2003`.
#[tokio::test]
async fn extension_role_is_refused_repo_catalogue_mutations() -> anyhow::Result<()> {
    let sock = spawn_server("catalog-role", state_with().await?)?;
    let mut reader = connect(&sock).await?;
    send_json(
        &mut reader,
        &json!({
            "v": 2, "id": "h0", "kind": "request", "method": "session.open",
            "params": {"role": "extension", "accept": ["v2"]}
        }),
    )
    .await?;
    let _caps = read_json(&mut reader).await?;
    send_json(
        &mut reader,
        &json!({
            "v": 2, "id": "c1", "kind": "request", "method": "repo.add",
            "params": {"path": "/tmp/anywhere"}
        }),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    assert_eq!(reply["error"]["code"], 2003, "role check: {reply}");
    Ok(())
}

/// M66 T3: `repo.add` validates like the discovery engine (`gix::discover`):
/// missing paths are `E3001` rejections before any side effect.
#[tokio::test]
async fn repo_add_rejects_missing_paths_with_e3001() -> anyhow::Result<()> {
    let sock = spawn_server("catalog-invalid", state_with().await?)?;
    let mut reader = connect(&sock).await?;
    handshake(&mut reader).await?;
    send_json(
        &mut reader,
        &json!({
            "v": 2, "id": "c1", "kind": "request", "method": "repo.add",
            "params": {"path": "/nonexistent/repo-add-m66"}
        }),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    assert_eq!(
        reply["error"]["code"], 3001,
        "E3001 on missing path: {reply}"
    );
    Ok(())
}
