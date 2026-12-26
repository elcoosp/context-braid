//! M96 — Settings window (`docs/milestones/M96.md`), T1's read seam.
//!
//! Acceptance criterion pinned here, quoting `docs/milestones/M96.md`:
//! > **T1.** Build panes bound to the config v2 schema with live validation
//! > and "restore defaults"; show effective values and their source layer.
//! > **A1.** Every config key is either exposed in UI or explicitly marked
//! > advanced/hidden in the schema.
//!
//! The settings panes cannot render "effective values and their source
//! layer" from the narrow `config.get` projection alone, so the daemon
//! serves `config.describe`: the full layered v2 view (every section with
//! its supplying layer), the validation problems and the live values the
//! editable controls bind to. The test drives the REAL seam — a spawned
//! daemon registry behind a real `AF_UNIX` protocol v2 server, request lines
//! on the socket — the same rig the M92 config-read tests use (INV-15: the
//! UI renders the daemon's honest state, never a local guess).

use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

/// The plan line this slice pins (M96 T1): a pane reads the layered v2
/// config with per-section source layers, live values and validation.
const M96_T1: &str = "Build panes bound to the config v2 schema with live validation and \"restore defaults\"; show effective values and their source layer.";

struct Rig {
    sock: PathBuf,
    _root: tempfile::TempDir,
}

/// Starts the daemon (actor system + protocol v2 server with the v1 shim)
/// on a scratch socket with the user config file pinned into the session
/// config — the same rig the M92 config-read tests use.
async fn spawn(tag: &str, user_config: &Path) -> anyhow::Result<Rig> {
    let fake = Arc::new(FakePlatform::new());
    let (tx, _) = tokio::sync::broadcast::channel(16);
    let (root, dir_keep) = scratch(tag)?;
    let mut config = BraidConfig::default();
    config.repos.root_dir = root.to_string_lossy().into_owned();
    let daemon = braid_daemon::Daemon::start(config, tx, fake.handles()).await?;
    let sock = dir_keep.path().join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    let served = daemon.registry.clone();
    // Owned before the spawn: the server task is 'static and cannot borrow
    // the test's `&Path`.
    let pinned_user_config = user_config.to_path_buf();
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
        _root: dir_keep,
    })
}

fn scratch(tag: &str) -> anyhow::Result<(PathBuf, tempfile::TempDir)> {
    let dir = tempfile::Builder::new()
        .prefix(&format!("braid-m96-{tag}-"))
        .tempdir()?;
    Ok((dir.path().to_path_buf(), dir))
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

/// T1 + A1: `config.describe` serves every v2 section with its source
/// layer, the live editable values and no fabricated problems — the pane
/// catalogue is complete, so nothing hides implicitly (A1).
#[tokio::test]
async fn describe_serves_every_section_with_its_layer() -> anyhow::Result<()> {
    let dir = tempfile::Builder::new()
        .prefix("braid-m96-describe-user-")
        .tempdir()?;
    let user_config = dir.path().join("config.toml");
    let rig = spawn("describe", &user_config).await?;

    let mut reader = connect(&rig.sock).await?;
    let _ = request(
        &mut reader,
        "h0",
        "session.open",
        json!({"role": "app", "accept": ["v2"]}),
    )
    .await?;
    let reply = request(&mut reader, "d1", "config.describe", json!({})).await?;
    assert_eq!(reply["kind"], "response", "{reply}");
    let result = reply["result"]
        .as_object()
        .expect("config.describe answers a result object");

    // Every v2 section is described exactly once (A1: the pane catalogue
    // is complete; nothing hides implicitly).
    let sections = result["sections"].as_array().expect("sections array");
    let names: Vec<&str> = sections
        .iter()
        .filter_map(|s| s["section"].as_str())
        .collect();
    // M129 slice-4 baseline repair: the count was pinned before the
    // `cli_capture` section joined ConfigV2 (the loop below already
    // expected it) — the catalogue is 18 sections now.
    assert_eq!(names.len(), 18, "one entry per ConfigV2 section: {names:?}");
    for section in [
        "repos",
        "editors",
        "terminals",
        "notifications",
        "privacy",
        "forge",
        "logs",
        "matching",
        "cli_capture",
    ] {
        assert!(names.contains(&section), "{section} rides the describe");
    }

    // A fresh daemon with no user file reports every section at the
    // defaults layer (INV-15: honest provenance, no invented user layer).
    for entry in sections {
        assert_eq!(
            entry["layer"], "default",
            "an unset section reports the defaults layer: {entry}"
        );
    }
    // The privacy section carries the effective default (off — M14 T4).
    let privacy = sections
        .iter()
        .find(|s| s["section"] == "privacy")
        .expect("privacy rides the catalogue");
    assert_eq!(privacy["value"]["auto_download_zip"], json!(false));

    // The live values the editable controls bind to.
    let live = &result["live"];
    assert_eq!(live["paused"], json!(false));
    assert_eq!(live["auto_download_zip"], json!(false));

    // The user path rides so the pane can name the file it would edit.
    assert_eq!(
        result["user_path"],
        json!(user_config.to_string_lossy()),
        "the describe names the user file the panes edit"
    );
    Ok(())
}

/// T1: the layers follow the user file — a `[privacy]` override is the
/// `user` layer, the untouched sections stay `default`, and the live
/// values answer through the registry (the values the panes edit).
#[tokio::test]
async fn user_file_overrides_report_the_user_layer() -> anyhow::Result<()> {
    let dir = tempfile::Builder::new()
        .prefix("braid-m96-user-layer-")
        .tempdir()?;
    let user_config = dir.path().join("config.toml");
    // The CLI's exact write path (M14 T2): materialize the stamped v2
    // defaults, then a comment-preserving dotted edit — no hand-assembled
    // TOML, so the section cannot collide with the serialized one.
    let raw = braid_model::config_v2::ConfigV2::from_v1(&BraidConfig::default()).to_toml()?;
    let edited =
        braid_model::config_v2::set_value_preserving(&raw, "privacy.auto_download_zip", "true")?;
    braid_model::config_v2::write_atomic(&user_config, &edited)?;
    let rig = spawn("user-layer", &user_config).await?;

    let mut reader = connect(&rig.sock).await?;
    let _ = request(
        &mut reader,
        "h0",
        "session.open",
        json!({"role": "app", "accept": ["v2"]}),
    )
    .await?;
    let reply = request(&mut reader, "d1", "config.describe", json!({})).await?;
    let sections = reply["result"]["sections"].as_array().expect("sections");

    let privacy = sections
        .iter()
        .find(|s| s["section"] == "privacy")
        .expect("privacy rides the catalogue");
    assert_eq!(privacy["layer"], "user", "the override reports its layer");
    assert_eq!(privacy["value"]["auto_download_zip"], json!(true));

    let editors = sections
        .iter()
        .find(|s| s["section"] == "editors")
        .expect("editors rides the catalogue");
    assert_eq!(
        editors["layer"], "user",
        "the stamped v2 document specifies editors explicitly"
    );
    Ok(())
}

/// T1 ("live validation"): a malformed user file surfaces the exact error
/// as a validation problem instead of failing the method — the pane shows
/// the honest state and the daemon keeps serving (M14 A1's doctor surface,
/// read-side).
#[tokio::test]
async fn a_malformed_user_file_surfaces_a_problem() -> anyhow::Result<()> {
    let dir = tempfile::Builder::new()
        .prefix("braid-m96-malformed-")
        .tempdir()?;
    let user_config = dir.path().join("config.toml");
    std::fs::write(&user_config, "this is not toml [[[\n")?;
    let rig = spawn("malformed", &user_config).await?;

    let mut reader = connect(&rig.sock).await?;
    let _ = request(
        &mut reader,
        "h0",
        "session.open",
        json!({"role": "app", "accept": ["v2"]}),
    )
    .await?;
    let reply = request(&mut reader, "d1", "config.describe", json!({})).await?;
    assert_eq!(
        reply["kind"], "response",
        "the describe still answers: {reply}"
    );
    let problems = reply["result"]["problems"].as_array().expect("problems");
    assert!(
        !problems.is_empty(),
        "the parse error surfaces as a validation problem"
    );
    // The daemon degrades to defaults (M14 A1) and says so honestly.
    let sections = reply["result"]["sections"].as_array().expect("sections");
    let privacy = sections
        .iter()
        .find(|s| s["section"] == "privacy")
        .expect("privacy rides the catalogue");
    assert_eq!(
        privacy["layer"], "default",
        "a malformed file yields the defaults layer"
    );
    Ok(())
}

/// The pinned plan line (M96 T1) is the one this slice's seam serves —
/// kept in one place so the PR body and the test cannot drift apart.
#[test]
fn the_pinned_plan_line_is_t1() {
    let plan = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/milestones/M96.md"
    ))
    .expect("the milestone file ships with the repo");
    assert!(
        plan.contains(M96_T1),
        "the milestone file must still carry the pinned T1 line"
    );
}
