//! M83 — the `diff.get` protocol v2 method (`docs/milestones/M83.md`):
//! the wire-up of the `braid_git::diff` service.
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//! - **M83 T3** — "Cache by (tree, tree) ids; expose `diff.get` API with
//!   pagination." (`diff_get_serves_the_tree_pair_diff` +
//!   `diff_get_paginates_the_file_list`)
//! - **M9 T3 / scopes** — `diff.get` is a repository content read: the
//!   `cli` role may call it, the `extension` role is refused `E2003`
//!   (`diff_get_is_read_scoped`).
//!
//! Harness mirrors `worktree_workspaces.rs` (M68) — same conventions.

use braid_daemon::{Daemon, RegistryHandle, SessionConfig, server::serve_with_session_config};
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m83-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

async fn registry_with() -> anyhow::Result<RegistryHandle> {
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

async fn handshake(reader: &mut BufReader<UnixStream>, role: &str) -> anyhow::Result<Value> {
    send_json(
        reader,
        &json!({
            "v": 2, "id": "h0", "kind": "request", "method": "session.open",
            "params": {"role": role, "accept": ["v2"]}
        }),
    )
    .await?;
    let reply = read_json(reader).await?;
    assert_eq!(reply["kind"], "response", "handshake must respond: {reply}");
    Ok(reply["result"].clone())
}

/// A two-commit repository (workspace git-CLI fixture convention): the
/// base tree, then an edit commit.
fn fixture_repo(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = temp_dir(tag)?.join("repo");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("seed.txt"), "seed\n")?;
    let steps: [&[&str]; 5] = [
        &["init", "-b", "main"],
        &["config", "user.email", "ci@contextbraid.dev"],
        &["config", "user.name", "CI"],
        &["add", "."],
        &["commit", "-m", "feat: seed"],
    ];
    for args in steps {
        let out = Command::new("git").args(args).current_dir(&dir).output()?;
        anyhow::ensure!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let base = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&dir)
        .output()?;
    let base = String::from_utf8_lossy(&base.stdout).trim().to_string();
    std::fs::write(dir.join("seed.txt"), "seed\nchanged\n")?;
    std::fs::write(dir.join("added.txt"), "new\n")?;
    let add = Command::new("git")
        .args(["add", "."])
        .current_dir(&dir)
        .output()?;
    anyhow::ensure!(
        add.status.success(),
        "git add failed: {}",
        String::from_utf8_lossy(&add.stderr)
    );
    let out = Command::new("git")
        .args(["commit", "--allow-empty", "-m", "feat: edits"])
        .current_dir(&dir)
        .output()?;
    anyhow::ensure!(
        out.status.success(),
        "edit commit failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::write(dir.join("base.txt"), base)?;
    Ok(dir)
}

/// M83 T3 over the wire: `diff.get` serves the cached tree-pair diff.
#[tokio::test]
async fn diff_get_serves_the_tree_pair_diff() -> anyhow::Result<()> {
    let registry = registry_with().await?;
    let sock = spawn_server("serve-sock", registry)?;
    let repo = fixture_repo("serve-repo")?;
    let base = std::fs::read_to_string(repo.join("base.txt"))?
        .trim()
        .to_string();
    let mut reader = connect(&sock).await?;
    handshake(&mut reader, "cli").await?;
    send_json(
        &mut reader,
        &json!({
            "v": 2, "id": "d1", "kind": "request", "method": "diff.get",
            "params": {"repo_path": repo.display().to_string(), "from": base, "to": "HEAD",
                       "include_patch": true}
        }),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    assert_eq!(reply["kind"], "response", "diff.get must respond: {reply}");
    let result = reply["result"]
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("diff.get must carry a typed result: {reply}"))?;
    assert_eq!(result["total_files"], 2, "two changed files: {reply}");
    assert_eq!(result["stats"]["files_changed"], 2);
    assert_eq!(result["stats"]["additions"], 2);
    let files = result["files"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("diff.get must carry the file list: {reply}"))?;
    let added = files
        .iter()
        .find(|file| file["path"] == "added.txt")
        .ok_or_else(|| anyhow::anyhow!("added.txt missing: {reply}"))?;
    assert_eq!(added["kind"], "added");
    // T2 over the wire: the patched request carries hunks + unified text.
    assert!(
        added["unified"]
            .as_str()
            .is_some_and(|text| text.contains("+new")),
        "the unified text must ride the patched request: {added}"
    );
    assert_eq!(added["hunks"].as_array().map_or(0, Vec::len), 1);
    Ok(())
}

/// M83 T3 over the wire: pagination slices the path-sorted list.
#[tokio::test]
async fn diff_get_paginates_the_file_list() -> anyhow::Result<()> {
    let registry = registry_with().await?;
    let sock = spawn_server("page-sock", registry)?;
    let repo = fixture_repo("page-repo")?;
    let base = std::fs::read_to_string(repo.join("base.txt"))?
        .trim()
        .to_string();
    let mut reader = connect(&sock).await?;
    handshake(&mut reader, "cli").await?;
    send_json(
        &mut reader,
        &json!({
            "v": 2, "id": "d2", "kind": "request", "method": "diff.get",
            "params": {"repo_path": repo.display().to_string(), "from": base, "to": "HEAD",
                       "offset": 1, "limit": 1}
        }),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    let result = reply["result"]
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("diff.get must carry a typed result: {reply}"))?;
    assert_eq!(result["total_files"], 2, "the total reflects all files");
    let files = result["files"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("the page must carry one file: {reply}"))?;
    assert_eq!(files.len(), 1, "offset 1 limit 1 → one file");
    assert_eq!(files[0]["path"], "seed.txt", "path-sorted page order");
    Ok(())
}

/// M9 T3 / scopes: `diff.get` is a Read — the extension role (Sense only)
/// is refused with the coded `E2003`.
#[tokio::test]
async fn diff_get_is_read_scoped() -> anyhow::Result<()> {
    let registry = registry_with().await?;
    let sock = spawn_server("scope-sock", registry)?;
    let repo = fixture_repo("scope-repo")?;
    let base = std::fs::read_to_string(repo.join("base.txt"))?
        .trim()
        .to_string();
    let mut reader = connect(&sock).await?;
    handshake(&mut reader, "extension").await?;
    send_json(
        &mut reader,
        &json!({
            "v": 2, "id": "d3", "kind": "request", "method": "diff.get",
            "params": {"repo_path": repo.display().to_string(), "from": base, "to": "HEAD"}
        }),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    assert_eq!(
        reply["kind"], "error",
        "the extension role must be refused: {reply}"
    );
    assert_eq!(reply["error"]["code"], 2003, "the scope refusal is coded");
    Ok(())
}
