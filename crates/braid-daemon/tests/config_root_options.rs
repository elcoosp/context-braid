//! M96 — Settings window (`docs/milestones/M96.md`), slice 2's write seam.
//!
//! Acceptance criterion pinned here, quoting `docs/milestones/M96.md`:
//! > **T2.** Repositories: roots, depth, ignore, discovered repos preview;
//! > Agents: per-platform enable/disable with permission status;
//! > Notifications: policies (M110) preview; Privacy: data inventory and
//! > toggles.
//!
//! The slice-1 Repositories pane only *lists* roots, pins and ignore globs;
//! the slice map (`M96.md` completion notes) reserves "per-root depth/ignore
//! editing" for this slice's **new write seam**: `config.root_options.set`
//! upserts one root's `RootOption` (the M66 per-root depth + ignore-glob
//! option) in the live config, persists it through the M14 v2 projection and
//! reads back honestly through `config.describe`. The test drives the REAL
//! seam — a spawned daemon registry behind a real `AF_UNIX` protocol v2
//! server, request lines on the socket — the same rig the slice-1 describe
//! tests use (INV-15: the pane shows the daemon's answer, never a local
//! guess).

use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

/// The plan line this slice pins (M96 T2): per-root depth/ignore editing.
const M96_T2: &str = "Repositories: roots, depth, ignore, discovered repos preview";

struct Rig {
    sock: PathBuf,
    user_config: PathBuf,
    root: PathBuf,
    _dir: tempfile::TempDir,
}

/// Starts the daemon on a scratch socket with the user config file pinned
/// into the session config and one configured discovery root inside the
/// scratch dir — the slice-1 rig plus a root the write seam can target.
async fn spawn(tag: &str) -> anyhow::Result<Rig> {
    let fake = Arc::new(FakePlatform::new());
    let (tx, _) = tokio::sync::broadcast::channel(16);
    let dir = tempfile::Builder::new()
        .prefix(&format!("braid-m96-rootopt-{tag}-"))
        .tempdir()?;
    let root = dir.path().join("repos");
    std::fs::create_dir_all(&root)?;
    let user_config = dir.path().join("config.toml");
    let mut config = BraidConfig::default();
    config.repos.root_dir = root.to_string_lossy().into_owned();
    config.repos.roots = vec![root.to_string_lossy().into_owned()];
    let daemon = braid_daemon::Daemon::start(config, tx, fake.handles()).await?;
    let sock = dir.path().join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    let served = daemon.registry.clone();
    let pinned_user_config = user_config.clone();
    tokio::spawn(async move {
        let _ = braid_daemon::server::serve_with_session_config(
            listener,
            served,
            braid_daemon::SessionConfig {
                heartbeat_ms: braid_daemon::protocol_v2::HEARTBEAT_MS,
                user_config_path: Some(pinned_user_config),
            },
        )
        .await;
    });
    Ok(Rig {
        sock,
        user_config,
        root,
        _dir: dir,
    })
}

async fn connect(sock: &Path) -> anyhow::Result<BufReader<UnixStream>> {
    let stream = UnixStream::connect(sock).await?;
    Ok(BufReader::new(stream))
}

async fn request(
    reader: &mut BufReader<UnixStream>,
    id: &str,
    method: &str,
    params: Value,
) -> anyhow::Result<Value> {
    let stream = reader.get_mut();
    stream
        .write_all(
            json!({
                "v": 2,
                "id": id,
                "kind": "request",
                "method": method,
                "params": params,
            })
            .to_string()
            .as_bytes(),
        )
        .await?;
    stream.write_all(b"\n").await?;
    stream.flush().await?;
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    if line.trim().is_empty() {
        anyhow::bail!("connection closed before a reply arrived");
    }
    Ok(serde_json::from_str(line.trim())?)
}

/// Opens the app session the settings window speaks on.
async fn open_session(reader: &mut BufReader<UnixStream>) -> anyhow::Result<()> {
    let reply = request(
        reader,
        "h0",
        "session.open",
        json!({"role": "app", "accept": ["v2"]}),
    )
    .await?;
    assert_eq!(reply["kind"], "response", "session.open answers: {reply}");
    Ok(())
}

/// The described `repos` section value (the panes' read-back path).
async fn described_repos(reader: &mut BufReader<UnixStream>) -> anyhow::Result<Value> {
    let reply = request(reader, "d1", "config.describe", json!({})).await?;
    let sections = reply["result"]["sections"].as_array().expect("sections");
    Ok(sections
        .iter()
        .find(|s| s["section"] == "repos")
        .cloned()
        .expect("repos rides the describe"))
}

/// T2 (write seam): a valid per-root edit upserts the root option in the
/// live config, persists it to the user file through the M14 v2 projection
/// and reads back through `config.describe` at the `user` layer — the pane's
/// edit lands where the loader will find it (no restart, M96 A2).
#[tokio::test]
async fn root_options_set_upserts_persists_and_reads_back() -> anyhow::Result<()> {
    let rig = spawn("set").await?;
    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;

    let root = rig.root.to_string_lossy().into_owned();
    let reply = request(
        &mut reader,
        "w1",
        "config.root_options.set",
        json!({"root": root, "depth": 2, "ignore": ["target", "node_modules"]}),
    )
    .await?;
    assert_eq!(reply["kind"], "response", "the write answers: {reply}");
    let changed = reply["result"]["changed"].as_array().expect("changed");
    assert!(
        changed
            .iter()
            .any(|k| k.as_str().unwrap_or("").contains("depth")),
        "the changed keys name the depth: {changed:?}"
    );
    assert!(
        changed
            .iter()
            .any(|k| k.as_str().unwrap_or("").contains("ignore")),
        "the changed keys name the ignore set: {changed:?}"
    );

    // Read back through the describe: the section value carries the
    // upserted option and the layer follows the persisted file (user).
    let repos = described_repos(&mut reader).await?;
    let options = repos["value"]["root_options"].as_array().expect("options");
    assert_eq!(options.len(), 1, "one root option after the upsert");
    assert_eq!(options[0]["path"], json!(root));
    assert_eq!(options[0]["depth"], json!(2));
    assert_eq!(options[0]["ignore"], json!(["target", "node_modules"]));

    // The M14 projection wrote the v2 document the loader reads.
    let written = std::fs::read_to_string(&rig.user_config)?;
    assert!(
        written.contains("root_options"),
        "the user file carries the root options: {written}"
    );
    Ok(())
}

/// T2: a root the daemon does not configure is refused with the coded
/// `E3003` config-value rejection — the pane cannot invent a root the
/// discovery engine will never walk (INV-15).
#[tokio::test]
async fn unknown_root_is_refused_with_e3003() -> anyhow::Result<()> {
    let rig = spawn("unknown-root").await?;
    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;

    let reply = request(
        &mut reader,
        "w2",
        "config.root_options.set",
        json!({"root": "/elsewhere/not-a-root", "depth": 1, "ignore": []}),
    )
    .await?;
    assert_eq!(
        reply["kind"], "error",
        "an unknown root is an error: {reply}"
    );
    assert_eq!(
        reply["error"]["code"], 3003,
        "the coded E3003 config-value rejection: {reply}"
    );
    Ok(())
}

/// T2: the depth bound is enforced with the coded `E3004` params rejection —
/// the write seam carries the same validation discipline as the rest of the
/// config surface (M96 A2: invalid input shows inline errors, so the error
/// must be coded and specific).
#[tokio::test]
async fn depth_bound_violation_is_refused_with_e3004() -> anyhow::Result<()> {
    let rig = spawn("depth-bound").await?;
    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;

    let root = rig.root.to_string_lossy().into_owned();
    let reply = request(
        &mut reader,
        "w3",
        "config.root_options.set",
        json!({"root": root, "depth": 4096, "ignore": []}),
    )
    .await?;
    assert_eq!(
        reply["kind"], "error",
        "an over-bound depth is an error: {reply}"
    );
    assert_eq!(
        reply["error"]["code"], 3004,
        "the coded E3004 params rejection: {reply}"
    );

    // An empty ignore glob is the same class of params violation.
    let reply = request(
        &mut reader,
        "w4",
        "config.root_options.set",
        json!({"root": root, "depth": 2, "ignore": ["   "]}),
    )
    .await?;
    assert_eq!(reply["kind"], "error", "a blank glob is an error: {reply}");
    assert_eq!(
        reply["error"]["code"], 3004,
        "the coded E3004 params rejection: {reply}"
    );
    Ok(())
}

/// T2: the `changed: []` no-op — a set whose values equal the stored option
/// still persists nothing and answers the empty change list (the same
/// honesty `config.set` reports), so the pane never shows a phantom edit.
#[tokio::test]
async fn identical_values_report_no_change() -> anyhow::Result<()> {
    let rig = spawn("no-op").await?;
    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;

    let root = rig.root.to_string_lossy().into_owned();
    let first = request(
        &mut reader,
        "w5",
        "config.root_options.set",
        json!({"root": root, "depth": 3, "ignore": ["vendor"]}),
    )
    .await?;
    assert_eq!(first["kind"], "response", "{first}");
    let again = request(
        &mut reader,
        "w6",
        "config.root_options.set",
        json!({"root": root, "depth": 3, "ignore": ["vendor"]}),
    )
    .await?;
    assert_eq!(again["kind"], "response", "{again}");
    let changed = again["result"]["changed"].as_array().expect("changed");
    assert!(
        changed.is_empty(),
        "an identical set changes nothing: {changed:?}"
    );
    Ok(())
}

/// The pinned plan line (M96 T2) is the one this slice's seam serves —
/// kept in one place so the PR body and the test cannot drift apart.
#[test]
fn the_pinned_plan_line_is_t2() {
    let plan = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/milestones/M96.md"
    ))
    .expect("the milestone file ships with the repo");
    assert!(
        plan.contains(M96_T2),
        "the milestone file must still carry the pinned T2 line"
    );
}
