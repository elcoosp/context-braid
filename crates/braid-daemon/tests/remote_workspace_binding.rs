//! M210 — Dev containers, Codespaces and remote editor workspaces
//! (`docs/milestones/M210.md`).
//!
//! Pins the roadmap acceptance criteria verbatim so reviewers can verify
//! plan-fidelity:
//!
//! > **A1.** A VS Code window attached to a dev container maps to the right
//! > repo.
//! > **A2.** Codespaces sessions show in the dashboard with branch and
//! > status.
//!
//! The tests drive the real daemon (actor system + protocol v2 server) on
//! the deterministic fake platform: an `asp.report` whose location hint is
//! a `vscode-remote://` workspace — rejected with `E3004` before M210 —
//! now resolves through the M210 resolver (repo alias via the M209 trust
//! policy, forge ref via the M73 parser) and surfaces as a bound session.

use braid_daemon::RegistryHandle;
use braid_model::BraidConfig;
use braid_model::remote_host::{
    FakeRemoteHostPolicy, HostToken, RemoteHostId, RemoteHostTrust, RepoAlias,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

fn scratch(tag: &str) -> anyhow::Result<(PathBuf, tempfile::TempDir)> {
    let dir = tempfile::Builder::new()
        .prefix(&format!("braid-m210-{tag}-"))
        .tempdir()?;
    Ok((dir.path().to_path_buf(), dir))
}

struct Rig {
    registry: RegistryHandle,
    sock: PathBuf,
    _root: tempfile::TempDir,
}

/// Starts the daemon against `config`, serves protocol v2 on a scratch
/// socket and injects the remote-host trust policy under test.
async fn spawn(tag: &str, config: BraidConfig) -> anyhow::Result<Rig> {
    let fake = Arc::new(braid_platform::FakePlatform::new());
    let (tx, _) = tokio::sync::broadcast::channel(16);
    let daemon = braid_daemon::Daemon::start(config, tx, fake.handles()).await?;
    let (dir_path, dir_keep) = scratch(tag)?;
    let sock = dir_path.join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    let served = daemon.registry.clone();
    tokio::spawn(async move {
        let _ = braid_daemon::server::serve_with_session_config(
            listener,
            served,
            braid_daemon::SessionConfig::default(),
        )
        .await;
    });
    Ok(Rig {
        registry: daemon.registry,
        sock,
        _root: dir_keep,
    })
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

async fn request(
    reader: &mut BufReader<UnixStream>,
    id: &str,
    method: &str,
    params: Value,
) -> anyhow::Result<Value> {
    send_json(
        reader,
        &json!({
            "v": 2,
            "id": id,
            "kind": "request",
            "method": method,
            "params": params,
        }),
    )
    .await?;
    read_json(reader).await
}

async fn open_session(reader: &mut BufReader<UnixStream>) -> anyhow::Result<()> {
    let reply = request(
        reader,
        "h0",
        "session.open",
        json!({"role": "cli", "accept": ["v2"]}),
    )
    .await?;
    assert_eq!(reply["kind"], "response", "session.open: {reply}");
    Ok(())
}

fn config_with_root(root: &Path) -> BraidConfig {
    let mut config = BraidConfig::default();
    config.repos.root_dir = root.to_string_lossy().into_owned();
    config
}

/// The trust policy under test: `buildbot.lab` is trusted and aliased to the
/// local repo `monorepo` (the M209 seam the M210 resolver consults).
fn trusted_policy() -> Arc<dyn braid_model::remote_host::RemoteHostPolicy> {
    Arc::new(
        FakeRemoteHostPolicy::admitting([(
            RemoteHostId::new("buildbot.lab"),
            RemoteHostTrust {
                repo_alias: Some(RepoAlias::new("monorepo")),
                token: HostToken::new("tok-buildbot"),
            },
        )])
        .with_alias("buildbot.lab", RepoAlias::new("monorepo")),
    )
}

/// A1 (quoted above): a VS Code window attached to a dev container maps to
/// the right repo. The report's location hint is a `vscode-remote://`
/// workspace — the resolver binds it to the trusted host's repo alias, so
/// the session lists under `monorepo` instead of being rejected.
#[tokio::test]
async fn dev_container_report_maps_to_the_right_repo() -> anyhow::Result<()> {
    let (root, _keep) = scratch("a1-devcontainer")?;
    let rig = spawn("a1-devcontainer", config_with_root(&root)).await?;
    rig.registry.apply_remote_hosts(trusted_policy()).await;

    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;
    let reply = request(
        &mut reader,
        "a1",
        "asp.report",
        json!({
            "agent": "vscode",
            "session_id": "dev-container-1",
            "state": "working",
            "repo": "vscode-remote://dev-container+buildbot.lab/workspaces/widget",
            "branch": "feature/widget",
        }),
    )
    .await?;
    assert_eq!(reply["kind"], "response", "the remote hint binds: {reply}");

    let sessions = request(&mut reader, "a1b", "session.list", json!({})).await?;
    let entries = sessions["result"]["sessions"]
        .as_array()
        .expect("session.list answers");
    let bound = entries
        .iter()
        .find(|s| {
            s["id"]
                .as_str()
                .is_some_and(|id| id.contains("dev-container-1"))
        })
        .expect("the remote session appears");
    assert_eq!(
        bound["repo"].as_str(),
        Some("monorepo"),
        "the dev-container session binds to the trusted host's repo alias (A1)"
    );
    Ok(())
}

/// A2 (quoted above): codespaces sessions show in the dashboard with branch
/// and status. The hint resolves through the forge-based mapping (the
/// report's remote URL parses to owner/repo, T2) and the assembled
/// dashboard carries the session's tab with its branch and working status.
#[tokio::test]
async fn codespaces_report_shows_branch_and_status() -> anyhow::Result<()> {
    let (root, _keep) = scratch("a2-codespaces")?;
    // The local clone the codespace maps onto (T2's forge mapping anchors a
    // remote session to the repo the operator actually has on disk).
    let repo_dir = root.join("monorepo");
    std::fs::create_dir_all(&repo_dir)?;
    let init = std::process::Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(&repo_dir)
        .output()?;
    assert!(init.status.success(), "git init fixture failed");
    let rig = spawn("a2-codespaces", config_with_root(&root)).await?;
    // No alias configured: the forge ref from the report's remote URL is the
    // binding (T2 "Forge-based mapping for Codespaces (owner/repo/branch)").
    rig.registry
        .apply_remote_hosts(Arc::new(FakeRemoteHostPolicy::admitting(Vec::<(
            RemoteHostId,
            RemoteHostTrust,
        )>::new())))
        .await;

    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;
    let reply = request(
        &mut reader,
        "a2",
        "asp.report",
        json!({
            "agent": "vscode",
            "session_id": "codespace-1",
            "state": "working",
            "repo": "vscode-remote://codespaces+monorepo-codespace/_workspaces/repo",
            "url": "https://github.com/acme/monorepo.git",
            "title": "codespace-1 — refactor the widget",
            "branch": "feature/codespace",
        }),
    )
    .await?;
    assert_eq!(reply["kind"], "response", "the codespace binds: {reply}");

    let dashboard = request(&mut reader, "a2b", "dashboard.get", json!({})).await?;
    let projects = dashboard["result"]["projects"]
        .as_array()
        .expect("dashboard.get answers");
    let project = projects
        .iter()
        .find(|p| {
            p["repo_name"]
                .as_str()
                .is_some_and(|name| name.contains("monorepo"))
        })
        .expect("the codespace session shows under its forge-mapped repo");
    let tab = project["tabs"]
        .as_array()
        .expect("the project carries tabs")
        .iter()
        .find(|t| {
            t["title"]
                .as_str()
                .is_some_and(|title| title.contains("codespace-1"))
        })
        .expect("the codespace tab appears");
    assert_eq!(
        tab["branch"].as_str(),
        Some("feature/codespace"),
        "the codespace session shows its branch (A2)"
    );
    assert_eq!(
        tab["status"].as_str(),
        Some("working"),
        "the codespace session shows its status (A2)"
    );
    Ok(())
}

/// A1 guard: an untrusted host's remote hint never binds to a repo it was
/// not trusted under — the resolver answers no alias, and the report still
/// surfaces (honest state) without a fabricated binding.
#[tokio::test]
async fn untrusted_remote_hint_does_not_fabricate_a_binding() -> anyhow::Result<()> {
    let (root, _keep) = scratch("a1-untrusted")?;
    let rig = spawn("a1-untrusted", config_with_root(&root)).await?;
    rig.registry.apply_remote_hosts(trusted_policy()).await;

    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;
    let reply = request(
        &mut reader,
        "u1",
        "asp.report",
        json!({
            "agent": "vscode",
            "session_id": "untrusted-1",
            "state": "working",
            "repo": "vscode-remote://dev-container+attacker.lab/workspaces/widget",
        }),
    )
    .await?;
    assert_eq!(
        reply["kind"], "response",
        "the session still surfaces: {reply}"
    );

    let sessions = request(&mut reader, "u1b", "session.list", json!({})).await?;
    let entries = sessions["result"]["sessions"]
        .as_array()
        .expect("session.list answers");
    let entry = entries
        .iter()
        .find(|s| {
            s["id"]
                .as_str()
                .is_some_and(|id| id.contains("untrusted-1"))
        })
        .expect("the untrusted-host session appears");
    assert_eq!(
        entry["repo"].as_str(),
        None,
        "no alias is fabricated for an untrusted host (INV-15 honest state)"
    );
    Ok(())
}
