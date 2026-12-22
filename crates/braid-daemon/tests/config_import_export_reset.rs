//! M96 — Settings window (`docs/milestones/M96.md`), slice 3's write seam.
//!
//! Acceptance criteria pinned here, quoting `docs/milestones/M96.md`:
//! > **T3.** Search within settings; deep link to panes.
//! > **T4.** Import/export settings; reset.
//!
//! and the slice-3 note in the completion section: "import/export/reset
//! (T3/T4) — one coherent write seam with restore-defaults".
//!
//! The seam is ONE coherent write path: `config.export` returns the
//! effective v2 document the describe renders (the layered view, not a
//! private projection), `config.import` validates a document through the
//! same loader the daemon boots with and lands it in the live config +
//! the session-pinned user file (A2: no restart), and `config.reset`
//! restores defaults per v2 section by removing them from the user
//! document — defaults inherit through the layering, the transport
//! `[daemon]` section is never reset (the daemon cannot start without
//! it). The test drives the REAL seam — a spawned daemon registry behind
//! a real `AF_UNIX` protocol v2 server, request lines on the socket — the
//! same rig the slice-1/2 config tests use (INV-15: read-back through
//! `config.describe`, never a local guess).

use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

/// The plan lines this slice pins (M96 T3/T4).
const M96_T4: &str = "Import/export settings; reset.";
const M96_SLICE_3: &str = "one coherent write seam with restore-defaults";

struct Rig {
    sock: PathBuf,
    user_config: PathBuf,
    root: PathBuf,
    _dir: tempfile::TempDir,
}

/// Starts the daemon on a scratch socket with the user config file pinned
/// into the session config and one configured discovery root inside the
/// scratch dir — the slice-2 rig (the import/reset write lands where the
/// describe reads back).
async fn spawn(tag: &str) -> anyhow::Result<Rig> {
    let fake = Arc::new(FakePlatform::new());
    let (tx, _) = tokio::sync::broadcast::channel(16);
    let dir = tempfile::Builder::new()
        .prefix(&format!("braid-m96-ioreset-{tag}-"))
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
    // The write seams land live (A2), so the daemon's `config.changed`
    // push and the legacy `sync_config` broadcast interleave with the
    // reply line — read past the events to this request's answer (REQ-020:
    // exactly one response per request id).
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).await?;
        if line.trim().is_empty() {
            anyhow::bail!("connection closed before a reply arrived");
        }
        let reply: Value = serde_json::from_str(line.trim())?;
        if reply["kind"] == "event" {
            continue;
        }
        if reply["id"] != json!(id) {
            continue;
        }
        return Ok(reply);
    }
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

/// The described row for one section (the panes' read-back path).
async fn described_section(
    reader: &mut BufReader<UnixStream>,
    section: &str,
) -> anyhow::Result<Value> {
    let reply = request(reader, "d", "config.describe", json!({})).await?;
    let sections = reply["result"]["sections"].as_array().expect("sections");
    Ok(sections
        .iter()
        .find(|s| s["section"] == section)
        .cloned()
        .unwrap_or(Value::Null))
}

/// The live `config.get` projection (A2: the running daemon serves the
/// imported values without a restart).
async fn live_auto_download(reader: &mut BufReader<UnixStream>) -> anyhow::Result<bool> {
    let reply = request(reader, "g", "config.get", json!({})).await?;
    Ok(reply["result"]["auto_download_zip"]
        .as_bool()
        .expect("auto_download_zip"))
}

/// T4 (write seam): export returns the effective document the describe
/// renders; importing it back is an honest no-op; an edited document
/// lands in the live config and the pinned user file without a restart —
/// and the read-back describe carries the new values at the `user` layer.
#[tokio::test]
async fn export_import_round_trip_lands_without_restart() -> anyhow::Result<()> {
    let rig = spawn("round-trip").await?;
    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;

    // A real setting first, staged through the import seam itself so the
    // write lands on the session-pinned file (the file the describe reads
    // back — INV-15; `config.set` persists to the daemon's own path).
    let staged = format!(
        "schema_version = 2\n\n[daemon]\nsocket_path = \"/tmp/braid.sock\"\nprotocol_v1_shim = true\n\n[privacy]\nauto_download_zip = true\n\n[repos]\nroots = [\"{}\"]\n",
        rig.root.to_string_lossy()
    );
    let reply = request(
        &mut reader,
        "w0",
        "config.import",
        json!({"document": staged}),
    )
    .await?;
    assert_eq!(
        reply["kind"], "response",
        "the staged import lands: {reply}"
    );
    assert!(live_auto_download(&mut reader).await?, "the flag is live");

    // Export: the effective v2 document (what the describe shows).
    let reply = request(&mut reader, "e1", "config.export", json!({})).await?;
    assert_eq!(reply["kind"], "response", "export answers: {reply}");
    let document = reply["result"]["document"]
        .as_str()
        .expect("the export document")
        .to_string();
    assert!(
        document.contains("schema_version = 2"),
        "the export is a v2 document: {document}"
    );
    assert!(
        document.contains("auto_download_zip = true"),
        "the export carries the live setting: {document}"
    );

    // Re-importing the exact document changes nothing (the honest no-op
    // the write seams answer so no pane shows a phantom edit).
    let reply = request(
        &mut reader,
        "i1",
        "config.import",
        json!({"document": document}),
    )
    .await?;
    assert_eq!(reply["kind"], "response", "the re-import answers: {reply}");
    let changed = reply["result"]["changed"].as_array().expect("changed");
    assert!(
        changed.is_empty(),
        "an identical import changes nothing live: {changed:?}"
    );

    // An edited import lands live and on disk (A2: no restart).
    let edited = document.replace("auto_download_zip = true", "auto_download_zip = false");
    assert_ne!(edited, document, "the edit must change the document");
    let reply = request(
        &mut reader,
        "i2",
        "config.import",
        json!({"document": edited}),
    )
    .await?;
    assert_eq!(
        reply["kind"], "response",
        "the edited import answers: {reply}"
    );
    let changed = reply["result"]["changed"].as_array().expect("changed");
    assert!(
        changed
            .iter()
            .any(|k| k.as_str() == Some("auto_download_zip")),
        "the changed keys name the flip: {changed:?}"
    );
    assert!(
        !live_auto_download(&mut reader).await?,
        "the imported value is live without a restart (A2)"
    );
    let written = std::fs::read_to_string(&rig.user_config)?;
    assert!(
        written.contains("auto_download_zip = false"),
        "the pinned user file carries the import: {written}"
    );
    let privacy = described_section(&mut reader, "privacy").await?;
    assert_eq!(
        privacy["layer"],
        json!("user"),
        "the layer follows the file"
    );
    assert_eq!(privacy["value"]["auto_download_zip"], json!(false));
    Ok(())
}

/// T4: a document the loader rejects (malformed TOML, or a v2 document
/// that fails `ConfigV2::validate`) is refused with the coded `E3003`
/// carrying the exact problem — the pane's inline error (M96 A2), and
/// neither the live config nor the user file moves.
#[tokio::test]
async fn import_rejects_malformed_and_invalid_documents_with_e3003() -> anyhow::Result<()> {
    let rig = spawn("reject").await?;
    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;

    // Malformed TOML.
    let reply = request(
        &mut reader,
        "i3",
        "config.import",
        json!({"document": "this is [ not toml"}),
    )
    .await?;
    assert_eq!(reply["kind"], "error", "garbage is an error: {reply}");
    assert_eq!(
        reply["error"]["code"], 3003,
        "the coded E3003 config-value rejection: {reply}"
    );

    // A well-formed v2 document that fails validation (`min_working_ms = 0`
    // is the loader's own actionable finding).
    let invalid = "schema_version = 2\n\n[notifications]\nmin_working_ms = 0\n";
    let reply = request(
        &mut reader,
        "i4",
        "config.import",
        json!({"document": invalid}),
    )
    .await?;
    assert_eq!(
        reply["kind"], "error",
        "an invalid document is an error: {reply}"
    );
    assert_eq!(
        reply["error"]["code"], 3003,
        "the coded E3003 validation rejection: {reply}"
    );
    let message = reply["error"]["message"].as_str().unwrap_or("");
    assert!(
        message.contains("min_working_ms"),
        "the rejection names the exact problem: {message}"
    );

    // Neither attempt touched the live state or the file.
    assert!(
        !live_auto_download(&mut reader).await?,
        "a rejected import never flips the live state"
    );
    assert!(
        !rig.user_config.exists(),
        "a rejected import never writes the user file"
    );
    Ok(())
}

/// T4 (restore defaults, the T1 restore-defaults deferred to this slice):
/// `config.reset` removes the named v2 sections from the user document so
/// defaults inherit through the layering — the reset section reads back at
/// the `default` layer, the untouched sections keep their values, and the
/// live state follows without a restart (A2).
#[tokio::test]
async fn reset_restores_one_section_to_defaults_without_restart() -> anyhow::Result<()> {
    let rig = spawn("reset-one").await?;
    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;

    // Two user settings in two different sections: only one is reset.
    let reply = request(
        &mut reader,
        "i5",
        "config.import",
        json!({"document": format!(
            "schema_version = 2\n\n[privacy]\nauto_download_zip = true\n\n[repos]\nignore = [\"vendor\"]\nroots = [\"{}\"]\n",
            rig.root.to_string_lossy()
        )}),
    )
    .await?;
    assert_eq!(
        reply["kind"], "response",
        "the staged import answers: {reply}"
    );
    assert!(
        live_auto_download(&mut reader).await?,
        "the staged value is live"
    );

    // Reset only the privacy section.
    let reply = request(
        &mut reader,
        "r1",
        "config.reset",
        json!({"sections": ["privacy"]}),
    )
    .await?;
    assert_eq!(reply["kind"], "response", "the reset answers: {reply}");
    let changed = reply["result"]["changed"].as_array().expect("changed");
    assert!(
        changed
            .iter()
            .any(|k| k.as_str() == Some("auto_download_zip")),
        "the changed keys name the reset flip: {changed:?}"
    );
    assert!(
        !live_auto_download(&mut reader).await?,
        "the default is live without a restart (A2)"
    );

    // The reset section reads back at the default layer; the untouched
    // section keeps its user-layer value.
    let privacy = described_section(&mut reader, "privacy").await?;
    assert_eq!(
        privacy["layer"],
        json!("default"),
        "privacy is back to defaults"
    );
    let repos = described_section(&mut reader, "repos").await?;
    assert_eq!(repos["layer"], json!("user"), "repos stays user-owned");
    assert_eq!(
        repos["value"]["ignore"],
        json!(["vendor"]),
        "the untouched section keeps its value"
    );
    let written = std::fs::read_to_string(&rig.user_config)?;
    assert!(
        !written.contains("[privacy]"),
        "the reset section left the file: {written}"
    );
    assert!(
        written.contains("[repos]"),
        "the untouched section stays in the file: {written}"
    );
    Ok(())
}

/// T4: the whole-document reset (empty `sections`) restores every
/// settings section — but the `[daemon]` transport section is never
/// reset (the daemon cannot start without it, M14's carry-over rule), so
/// it survives in the file.
#[tokio::test]
async fn whole_reset_restores_every_settings_section_but_keeps_daemon() -> anyhow::Result<()> {
    let rig = spawn("reset-all").await?;
    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;

    let reply = request(
        &mut reader,
        "i6",
        "config.import",
        json!({"document": format!(
            "schema_version = 2\n\n[daemon]\nsocket_path = \"/tmp/braid.sock\"\nprotocol_v1_shim = true\n\n[privacy]\nauto_download_zip = true\n\n[repos]\nignore = [\"vendor\"]\nroots = [\"{}\"]\n\n[editors]\nfavorite = \"zed\"\n",
            rig.root.to_string_lossy()
        )}),
    )
    .await?;
    assert_eq!(
        reply["kind"], "response",
        "the staged import answers: {reply}"
    );

    let reply = request(&mut reader, "r2", "config.reset", json!({})).await?;
    assert_eq!(
        reply["kind"], "response",
        "the whole reset answers: {reply}"
    );
    assert!(
        !live_auto_download(&mut reader).await?,
        "the whole reset restores the default"
    );
    let written = std::fs::read_to_string(&rig.user_config)?;
    assert!(
        !written.contains("[privacy]") && !written.contains("[editors]"),
        "the settings sections left the file: {written}"
    );
    assert!(
        written.contains("socket_path"),
        "the [daemon] transport section is never reset: {written}"
    );
    // The reset document is still a valid, clean layered view.
    let privacy = described_section(&mut reader, "privacy").await?;
    assert_eq!(privacy["layer"], json!("default"));
    Ok(())
}

/// T4: an unknown or non-resettable section is the coded `E3004` params
/// rejection listing the valid set — the `[daemon]` transport section is
/// deliberately absent from it.
#[tokio::test]
async fn reset_rejects_unknown_and_transport_sections_with_e3004() -> anyhow::Result<()> {
    let rig = spawn("reset-unknown").await?;
    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;

    for sections in [&["nope"][..], &["daemon"][..], &["privacy", "nope"][..]] {
        let reply = request(
            &mut reader,
            "r3",
            "config.reset",
            json!({"sections": sections}),
        )
        .await?;
        assert_eq!(
            reply["kind"], "error",
            "an unknown section is an error: {reply}"
        );
        assert_eq!(
            reply["error"]["code"], 3004,
            "the coded E3004 params rejection: {reply}"
        );
    }
    // The transport section's refusal names the rule.
    let reply = request(
        &mut reader,
        "r4",
        "config.reset",
        json!({"sections": ["daemon"]}),
    )
    .await?;
    let message = reply["error"]["message"].as_str().unwrap_or("");
    assert!(
        message.contains("daemon"),
        "the refusal names the transport section: {message}"
    );
    Ok(())
}

/// The pinned plan lines (M96 T3/T4 and the slice-3 note) are the ones
/// this slice's seam serves — kept in one place so the PR body and the
/// test cannot drift apart.
#[test]
fn the_pinned_plan_lines_are_t3_and_t4() {
    let plan = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/milestones/M96.md"
    ))
    .expect("the milestone file ships with the repo");
    assert!(
        plan.contains(M96_T4),
        "the milestone file must still carry the pinned T4 line"
    );
    assert!(
        plan.contains(M96_SLICE_3),
        "the milestone file must still carry the slice-3 note"
    );
}
