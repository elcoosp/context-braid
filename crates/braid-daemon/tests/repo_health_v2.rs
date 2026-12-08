//! M85 — the `repo.health` protocol v2 method (`docs/milestones/M85.md`):
//! the wire-up of the `braid_git::health` seam.
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//! - **M85 T3** — "Surface as repo badges and as gating checks in the
//!   apply flow (M140)." (`repo_health_serves_findings_and_signals` — the
//!   method is the badge data source; the apply flow rides M140)
//! - **M85 A2** — "Scanning is bounded (time/size) and runs off the main
//!   snapshot path." (the handler runs in `spawn_blocking` — INV-01; the
//!   bounds are the scanner's, pinned by `tests/repo_health.rs`)
//! - **M9 T3 / scopes** — `repo.health` is a Read: the `cli` role may call
//!   it, the `extension` role is refused `E2003` (`repo_health_is_read_scoped`).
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
    let dir = std::env::temp_dir().join(format!("braid-m85-{tag}-{}", std::process::id()));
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

/// A repository whose last commit leaks one AWS key and whose worktree
/// carries an untracked 11 MiB artifact (the workspace git-CLI fixture
/// convention).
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
    std::fs::write(
        dir.join("config.env"),
        "aws_key = \"AKIAQ2FBA3VNYFGXB4AH\"\n",
    )?;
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
        .args(["commit", "--allow-empty", "-m", "feat: config"])
        .current_dir(&dir)
        .output()?;
    anyhow::ensure!(
        out.status.success(),
        "commit failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::write(dir.join("build-output.bin"), vec![0u8; 11 * 1024 * 1024])?;
    Ok(dir)
}

/// M85 T3 over the wire: `repo.health` serves the findings (redacted) and
/// the signals the badge layer renders.
#[tokio::test]
async fn repo_health_serves_findings_and_signals() -> anyhow::Result<()> {
    let registry = registry_with().await?;
    let sock = spawn_server("health-sock", registry)?;
    let repo = fixture_repo("health-repo")?;
    let mut reader = connect(&sock).await?;
    handshake(&mut reader, "cli").await?;
    send_json(
        &mut reader,
        &json!({
            "v": 2, "id": "h1", "kind": "request", "method": "repo.health",
            "params": {"repo_path": repo.display().to_string()}
        }),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    assert_eq!(
        reply["kind"], "response",
        "repo.health must respond: {reply}"
    );
    let result = reply["result"]
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("repo.health must carry a typed result: {reply}"))?;
    let findings = result["findings"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("the findings list must ride the result: {reply}"))?;
    assert_eq!(findings.len(), 1, "the planted AWS key is one finding");
    assert_eq!(findings[0]["rule_id"], "aws-access-key");
    assert_eq!(findings[0]["path"], "config.env");
    // INV-08/INV-11 over the wire: the secret itself never rides the wire.
    let rendered = reply.to_string();
    assert!(
        !rendered.contains("AKIAQ2FBA3VNYFGXB4AH"),
        "the wire payload must be redacted: {rendered}"
    );
    let signals = result["signals"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("the signal list must ride the result: {reply}"))?;
    assert!(
        signals
            .iter()
            .any(|signal| signal["kind"] == "untracked_large_file"),
        "the untracked artifact must be reported: {signals:?}"
    );
    assert!(
        signals
            .iter()
            .any(|signal| signal["kind"] == "missing_ignore"),
        "the missing ignore entry must be reported: {signals:?}"
    );
    Ok(())
}

/// M9 T3 / scopes: `repo.health` is a Read — the extension role (Sense
/// only) is refused with the coded `E2003`.
#[tokio::test]
async fn repo_health_is_read_scoped() -> anyhow::Result<()> {
    let registry = registry_with().await?;
    let sock = spawn_server("scope-sock", registry)?;
    let repo = fixture_repo("scope-repo")?;
    let mut reader = connect(&sock).await?;
    handshake(&mut reader, "extension").await?;
    send_json(
        &mut reader,
        &json!({
            "v": 2, "id": "h2", "kind": "request", "method": "repo.health",
            "params": {"repo_path": repo.display().to_string()}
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
