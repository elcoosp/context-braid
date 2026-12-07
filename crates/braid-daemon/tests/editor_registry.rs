//! M59 — Editor registry and discovery (`docs/milestones/M59.md`).
//!
//! Pins the roadmap acceptance criteria verbatim so reviewers can verify
//! plan-fidelity:
//!
//! > **A1.** Unknown editor IDs are rejected with a coded error; the UI
//! > lists only installed editors.
//! > **A2.** Opening a repo works for every registry editor in the
//! > fake-platform contract tests and on a real Mac smoke run.
//!
//! The tests drive the real daemon (actor system + protocol v2 server) on
//! the deterministic fake platform: `config.set` validation (E3003), the
//! `config.get` editor catalogue (T2) and the custom-editor open path
//! (T3, direct argv spawn — never a shell).

use braid_daemon::RegistryHandle;
use braid_model::{BraidConfig, CustomEditor};
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

fn scratch(tag: &str) -> anyhow::Result<(PathBuf, tempfile::TempDir)> {
    let dir = tempfile::Builder::new()
        .prefix(&format!("braid-m59-{tag}-"))
        .tempdir()?;
    Ok((dir.path().to_path_buf(), dir))
}

fn custom_editor() -> CustomEditor {
    CustomEditor {
        id: "mycode".to_string(),
        label: "My Code".to_string(),
        command: vec!["/opt/bin/mycode".to_string(), "{path}".to_string()],
    }
}

/// Everything a socket test drives: the daemon's registry, the fake
/// platform for assertions, the socket path and the scratch root (alive
/// for the whole test).
struct Rig {
    registry: RegistryHandle,
    fake: Arc<FakePlatform>,
    sock: PathBuf,
    _root: tempfile::TempDir,
}

/// Starts the daemon against `root`, the fake platform returned for
/// assertions, and serves protocol v2 on a scratch socket (the scratch
/// tempdir stays alive for the whole test through the returned handle).
async fn spawn(tag: &str, config: BraidConfig) -> anyhow::Result<Rig> {
    let fake = Arc::new(FakePlatform::new());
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
        fake,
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

/// M59 A1: "Unknown editor IDs are rejected with a coded error" — and a
/// custom editor id is accepted (T3). The registry alias set validates too.
#[tokio::test]
async fn config_set_validates_against_registry_and_custom_editors() -> anyhow::Result<()> {
    let mut config = BraidConfig::default();
    let (root, _keep) = scratch("validate")?;
    config.repos.root_dir = root.to_string_lossy().into_owned();
    config.editor.custom = vec![custom_editor()];
    let rig = spawn("validate", config).await?;
    let mut reader = connect(&rig.sock).await?;
    let _ = request(
        &mut reader,
        "h0",
        "session.open",
        json!({"role": "cli", "accept": ["v2"]}),
    )
    .await?;

    // Unknown id → E3003 with the supported list.
    let reply = request(
        &mut reader,
        "c1",
        "config.set",
        json!({"favorite_editor": "not-an-editor"}),
    )
    .await?;
    assert_eq!(reply["kind"], "error", "{reply}");
    // The actor boundary stringifies the coded error, so the registry code
    // rides the message (the M29 envelope keeps the human-readable form).
    let message = reply["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("E3003") && message.contains("not-an-editor") && message.contains("zed"),
        "the rejection carries the coded error and the supported list: {message}"
    );

    // A registry alias validates.
    let reply = request(
        &mut reader,
        "c2",
        "config.set",
        json!({"favorite_editor": "sublime-text"}),
    )
    .await?;
    assert_eq!(
        reply["kind"], "response",
        "registry alias accepted: {reply}"
    );

    // A custom editor id validates (T3).
    let reply = request(
        &mut reader,
        "c3",
        "config.set",
        json!({"favorite_editor": "mycode"}),
    )
    .await?;
    assert_eq!(reply["kind"], "response", "custom id accepted: {reply}");
    Ok(())
}

/// M59 T2: `config.get` carries the editor catalogue — registry entries
/// plus the custom ones, each with the installed flag the platform probe
/// answers ("the UI lists only installed editors" — the data rides the
/// existing settings surface).
#[tokio::test]
async fn config_get_lists_the_editor_catalogue_with_installed_flags() -> anyhow::Result<()> {
    let mut config = BraidConfig::default();
    let (root, _keep) = scratch("catalogue")?;
    config.repos.root_dir = root.to_string_lossy().into_owned();
    config.editor.custom = vec![custom_editor()];
    let rig = spawn("catalogue", config).await?;
    // The probe "detects" VS Code and the custom editor's binary.
    rig.fake.apps.set_installed(&["com.microsoft.VSCode"]);

    let mut reader = connect(&rig.sock).await?;
    let _ = request(
        &mut reader,
        "h0",
        "session.open",
        json!({"role": "cli", "accept": ["v2"]}),
    )
    .await?;
    let reply = request(&mut reader, "g1", "config.get", json!({})).await?;
    assert_eq!(reply["kind"], "response", "{reply}");
    let editors = reply["result"]["editors"]
        .as_array()
        .expect("config.get carries the editors catalogue");
    let find = |id: &str| {
        editors
            .iter()
            .find(|entry| entry["id"] == id)
            .cloned()
            .unwrap_or(Value::Null)
    };
    // Registry entries: VS Code installed via the probe, Zed absent.
    assert_eq!(find("vscode")["installed"], true, "{editors:?}");
    assert_eq!(find("vscode")["custom"], false);
    assert_eq!(find("zed")["installed"], false);
    // Terminal-based editors probe their CLI names (absent on the fake).
    assert_eq!(find("emacs")["installed"], false);
    // The custom editor is listed with its own flag.
    assert_eq!(find("mycode")["custom"], true);
    assert_eq!(find("mycode")["installed"], false);
    Ok(())
}

/// M59 T3/A2: opening a repo through a *custom* editor launches its
/// validated argv template directly (the `{path}` substitution happened at
/// the emit site) — the fake activator records exactly that spawn.
#[tokio::test]
async fn repo_open_launches_a_custom_editor_through_its_argv_template() -> anyhow::Result<()> {
    let mut config = BraidConfig::default();
    let (root, _keep) = scratch("custom-open")?;
    config.repos.root_dir = root.to_string_lossy().into_owned();
    config.editor.favorite = "mycode".into();
    config.editor.custom = vec![custom_editor()];
    let fake = Arc::new(FakePlatform::new());
    let (tx, _) = tokio::sync::broadcast::channel(16);
    let daemon = braid_daemon::Daemon::start(config, tx, fake.handles()).await?;

    // A real repository inside the configured root (the discovery engine
    // validates `.git` via gix — same fixture style as the M66 tests).
    let repo = root.join("demo");
    std::fs::create_dir_all(&repo)?;
    let init = std::process::Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(&repo)
        .output()?;
    assert!(init.status.success(), "git init fixture failed");

    daemon
        .registry
        .open_target(repo.canonicalize()?, true)
        .await?;
    let opened = fake.activator.opened_editor_commands();
    assert_eq!(
        opened.len(),
        1,
        "the custom editor spawned exactly once: {opened:?}"
    );
    let (argv, path) = &opened[0];
    assert_eq!(
        argv,
        &vec![
            "/opt/bin/mycode".to_string(),
            repo.canonicalize()?.to_string_lossy().into_owned(),
        ],
        "the {{path}} token is substituted with the repo path"
    );
    assert_eq!(path, &repo.canonicalize()?);
    Ok(())
}
