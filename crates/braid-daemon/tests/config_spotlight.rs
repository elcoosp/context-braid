//! M100 — Spotlight indexing and Quick Look (`docs/milestones/M100.md`),
//! T3's wire seam: the daemon-owned `spotlight_indexing` flag through the
//! REAL protocol — a spawned daemon registry behind a real `AF_UNIX`
//! protocol v2 server, request lines on the socket (the M96 rig, INV-15:
//! read back through `config.get`/`config.describe`, never a local guess).
//!
//! Plan lines pinned here, quoting `docs/milestones/M100.md`:
//! > **T1.** CoreSpotlight donations with privacy controls (titles/metadata
//! > only, opt-in), deletion on removal.
//! > **T3.** Respect "do not index" setting.
//!
//! The setting is daemon-owned (M108's preferences consolidation): the
//! app's `SpotlightIndexer` reads it through `config.get`/`config.changed`
//! and answers the toggle through `config.set`, the same seam the
//! "Pause `ContextBraid`" flag rides (M91 T4). Persistence lands through
//! the executor's comment-preserving v2 edit (`[privacy]`), so the flip
//! survives restarts like every other privacy gate.

use braid_model::BraidConfig;
use braid_model::config_v2::ConfigV2;
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

/// The plan lines this suite pins (M100 T1/T3).
const M100_T1: &str = "CoreSpotlight donations with privacy controls (titles/metadata only, opt-in), deletion on removal.";
const M100_T3: &str = "Respect \"do not index\" setting.";

struct Rig {
    sock: PathBuf,
    user_config: PathBuf,
    _dir: tempfile::TempDir,
}

/// Starts the daemon on a scratch socket with the daemon's canonical
/// config file pinned to the same scratch file the session config names —
/// `config.set`'s persist arm writes the comment-preserving v2 edit
/// through `st.config_path`, so the flip lands where the describe and the
/// test read back (and the real user config is never touched).
async fn spawn(tag: &str) -> anyhow::Result<Rig> {
    let fake = Arc::new(FakePlatform::new());
    let (tx, _) = tokio::sync::broadcast::channel(16);
    let dir = tempfile::Builder::new()
        .prefix(&format!("braid-m100-spotlight-{tag}-"))
        .tempdir()?;
    let user_config = dir.path().join("config.toml");
    let config = BraidConfig::default();
    let daemon = braid_daemon::Daemon::with_config_path(
        config,
        tx,
        fake.handles(),
        Some(user_config.clone()),
    )
    .await?;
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
    // The write seams land live (A2), so the daemon's `config.changed`
    // push can interleave with the answer — read lines until the response
    // carrying the request id arrives (the push never carries one).
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).await?;
        if line.trim().is_empty() {
            continue;
        }
        let value: Value = serde_json::from_str(&line)?;
        if value.get("id").and_then(Value::as_str) == Some(id) {
            return Ok(value);
        }
    }
}

/// The v2 handshake every request helper assumes (the server rejects
/// everything before `session.open` with the coded `E2002`).
async fn open_session(reader: &mut BufReader<UnixStream>) -> anyhow::Result<()> {
    let reply = request(
        reader,
        "open-0",
        "session.open",
        json!({"role": "app", "accept": ["v2"]}),
    )
    .await?;
    assert_eq!(reply["kind"], "response", "session.open answers: {reply}");
    Ok(())
}

/// T3 through the real socket: the default is off (T1 "opt-in"), the
/// toggle rides `config.set` with the honest changed-keys answer, the
/// read-back (`config.get` + `config.describe`'s live projection) reports
/// what the daemon runs, and the persisted user file re-loads with the
/// flip so it survives a restart.
#[tokio::test]
async fn spotlight_indexing_toggles_read_back_and_persist() -> anyhow::Result<()> {
    let rig = spawn("toggle").await?;
    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;

    // T1 (opt-in): the fresh daemon reports the flag off.
    let get = request(&mut reader, "get-0", "config.get", json!({})).await?;
    let result = get
        .get("result")
        .ok_or_else(|| anyhow::anyhow!("config.get must answer a result: {get}"))?;
    assert_eq!(
        result.get("spotlight_indexing").and_then(Value::as_bool),
        Some(false),
        "M100 T1 (opt-in): the default must be off"
    );

    // T3: the toggle rides `config.set` and reports the honest key.
    let set = request(
        &mut reader,
        "set-0",
        "config.set",
        json!({ "spotlight_indexing": true }),
    )
    .await?;
    let changed: Vec<String> = set
        .pointer("/result/changed")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow::anyhow!("config.set must answer changed keys: {set}"))?
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    assert!(
        changed.contains(&"spotlight_indexing".to_string()),
        "M100 T3: the flip is a named changed key: {changed:?}"
    );

    // The read-back is the daemon's honest state, not the local flip.
    let get = request(&mut reader, "get-1", "config.get", json!({})).await?;
    let result = get
        .get("result")
        .ok_or_else(|| anyhow::anyhow!("config.get must answer a result: {get}"))?;
    assert_eq!(
        result.get("spotlight_indexing").and_then(Value::as_bool),
        Some(true),
        "the daemon runs the flipped value"
    );

    // The describe's live projection agrees (INV-15).
    let describe = request(&mut reader, "describe-0", "config.describe", json!({})).await?;
    let live = describe
        .pointer("/result/live")
        .ok_or_else(|| anyhow::anyhow!("config.describe must answer live: {describe}"))?;
    assert_eq!(
        live.get("spotlight_indexing").and_then(Value::as_bool),
        Some(true),
        "the describe projection binds the panes to the live value"
    );

    // Persistence: the comment-preserving v2 edit lands in the user file
    // and re-loads with the flip (the M14 T2/T3 semantics).
    let raw = std::fs::read_to_string(&rig.user_config)?;
    assert!(
        raw.contains("[privacy]") && raw.contains("spotlight_indexing = true"),
        "the persisted user file carries the [privacy] flip: {raw}"
    );
    let reloaded = ConfigV2::parse(&raw).map_err(|err| anyhow::anyhow!("reload: {err:?}"))?;
    assert!(reloaded.privacy.spotlight_indexing);
    assert!(reloaded.to_v1().spotlight_indexing);

    Ok(())
}

/// The persistence write is the per-key comment-preserving edit, so an
/// existing `[privacy]` document keeps its shape and comments.
#[tokio::test]
async fn spotlight_indexing_persists_as_a_comment_preserving_edit() -> anyhow::Result<()> {
    let rig = spawn("preserve").await?;
    std::fs::write(
        &rig.user_config,
        "# user settings\nschema_version = 2\n\n# privacy gates\n[privacy]\nauto_download_zip = true\n\n[repos]\nignore = [\"vendor\"]\n",
    )?;
    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;
    let set = request(
        &mut reader,
        "set-0",
        "config.set",
        json!({ "spotlight_indexing": true }),
    )
    .await?;
    assert!(
        set.get("result").is_some(),
        "config.set must succeed: {set}"
    );
    let raw = std::fs::read_to_string(&rig.user_config)?;
    assert!(
        raw.contains("# privacy gates") && raw.contains("# user settings"),
        "the comments survive the edit: {raw}"
    );
    assert!(
        raw.contains("auto_download_zip = true"),
        "the untouched neighbour key survives: {raw}"
    );
    assert!(
        raw.contains("spotlight_indexing = true"),
        "the new key landed in [privacy]: {raw}"
    );
    Ok(())
}

/// Silence the plan-quote lints: the constants exist to be quoted in
/// failures and reviews.
#[test]
fn plan_lines_are_pinned() {
    assert!(!M100_T1.is_empty());
    assert!(!M100_T3.is_empty());
}
