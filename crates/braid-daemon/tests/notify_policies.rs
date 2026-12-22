//! M96 — Settings window (`docs/milestones/M96.md`), slice 2's
//! notifications preview read for the Notifications pane.
//!
//! Acceptance criterion pinned here, quoting `docs/milestones/M96.md`:
//! > **T2.** Repositories: roots, depth, ignore, discovered repos preview;
//! > Agents: per-platform enable/disable with permission status;
//! > Notifications: policies (M110) preview; Privacy: data inventory and
//! > toggles.
//!
//! The M110 policy engine (`effective_policies()`) decides every delivery;
//! the pane previews exactly that set — the policies the daemon would
//! evaluate — instead of a pane-side re-derivation that could drift. The
//! preview is flattened for the wire (id, scope, kinds, actions, condition
//! and feature flags) so the pane renders rows without importing the full
//! M110 type graph; the daemon maps its own types, the pane never guesses.
//! M91 T4's pause gate rides the same read: while paused the set is empty.
//! The test drives the REAL seam — a spawned daemon behind a real `AF_UNIX`
//! protocol v2 server, request lines on the socket.

use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

/// The plan line this slice pins (M96 T2): the M110 policy preview.
const M96_T2: &str = "Notifications: policies (M110) preview";

struct Rig {
    sock: PathBuf,
    _dir: tempfile::TempDir,
}

/// Starts the daemon on a scratch socket with the paused gate preset — the
/// slice-1 rig plus the flag the preview must answer honestly.
async fn spawn_with_paused(tag: &str, paused: bool) -> anyhow::Result<Rig> {
    let fake = Arc::new(FakePlatform::new());
    let (tx, _) = tokio::sync::broadcast::channel(16);
    let dir = tempfile::Builder::new()
        .prefix(&format!("braid-m96-policies-{tag}-"))
        .tempdir()?;
    let mut config = BraidConfig::default();
    config.repos.root_dir = dir.path().to_string_lossy().into_owned();
    config.notifications.paused = paused;
    let daemon = braid_daemon::Daemon::start(config, tx, fake.handles()).await?;
    let sock = dir.path().join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    let served = daemon.registry.clone();
    tokio::spawn(async move {
        let _ = braid_daemon::server::serve_with_session_config(
            listener,
            served,
            braid_daemon::SessionConfig {
                heartbeat_ms: braid_daemon::protocol_v2::HEARTBEAT_MS,
                user_config_path: None,
            },
        )
        .await;
    });
    Ok(Rig { sock, _dir: dir })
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

/// T2: with the default config the preview answers the M110 T4
/// legacy-equivalent global policy — the exact set the delivery paths
/// evaluate — flattened into pane rows.
#[tokio::test]
async fn default_config_previews_the_legacy_global_policy() -> anyhow::Result<()> {
    let rig = spawn_with_paused("default", false).await?;
    let mut reader = connect(&rig.sock).await?;
    let open = request(
        &mut reader,
        "h0",
        "session.open",
        json!({"role": "app", "accept": ["v2"]}),
    )
    .await?;
    assert_eq!(open["kind"], "response", "session.open answers: {open}");

    let reply = request(&mut reader, "p1", "notifications.policies", json!({})).await?;
    assert_eq!(reply["kind"], "response", "the preview answers: {reply}");
    let result = reply["result"].as_object().expect("result object");
    assert_eq!(result["paused"], json!(false), "the gate rides the read");
    let policies = result["policies"].as_array().expect("policies array");
    assert_eq!(
        policies.len(),
        1,
        "the legacy-equivalent global policy previews: {policies:?}"
    );
    let policy = &policies[0];
    assert_eq!(policy["id"], json!("legacy-global"));
    assert_eq!(policy["scope"], json!("global"));
    assert_eq!(policy["enabled"], json!(true));
    let actions: Vec<&str> = policy["actions"]
        .as_array()
        .expect("actions")
        .iter()
        .filter_map(|a| a.as_str())
        .collect();
    assert!(
        actions.contains(&"banner") && actions.contains(&"sound"),
        "the legacy delivery actions ride the row: {actions:?}"
    );
    Ok(())
}

/// T2 + M91 T4: while the pause gate is set the preview answers the empty
/// policy set with `paused: true` — the pane shows the honest "nothing will
/// deliver" state instead of policies that would never fire (INV-15).
#[tokio::test]
async fn paused_gate_answers_an_empty_preview() -> anyhow::Result<()> {
    let rig = spawn_with_paused("paused", true).await?;
    let mut reader = connect(&rig.sock).await?;
    let _ = request(
        &mut reader,
        "h0",
        "session.open",
        json!({"role": "app", "accept": ["v2"]}),
    )
    .await?;
    let reply = request(&mut reader, "p2", "notifications.policies", json!({})).await?;
    assert_eq!(reply["kind"], "response", "{reply}");
    let result = reply["result"].as_object().expect("result object");
    assert_eq!(result["paused"], json!(true));
    let policies = result["policies"].as_array().expect("policies array");
    assert!(
        policies.is_empty(),
        "pause outranks every entry (M91 T4): {policies:?}"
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
