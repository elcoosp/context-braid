//! M98 — Global hotkeys and shortcut customization (`docs/milestones/M98.md`).
//!
//! Acceptance criteria pinned here, quoting `docs/milestones/M98.md`:
//! > **T1.** Register hotkeys via Carbon `RegisterEventHotKey`/modern API
//! > wrapper; actions: open cockpit, palette, cycle project, jump alert,
//! > toggle mute, pause.
//! > **T3.** Export to config; expose equivalent Raycast hotkey
//! > instructions.
//! > **A1.** Hotkeys work with the app in the background and are
//! > localized in help text.
//! > **A2.** Conflicts are flagged before saving.
//!
//! The seam is the daemon's real `shortcuts.describe` / `shortcuts.set`
//! protocol v2 pair over a spawned registry behind a real `AF_UNIX`
//! server (the same rig the settings-family tests use): the describe
//! serves the action catalogue with its Raycast instructions and the
//! effective `[shortcuts]` bindings the layered loader reports, the set
//! lands one binding through the same document write seam
//! `config.import` uses (verbatim persist, live apply — A2-style no-op
//! honesty) and rejects unknown actions, grammar violations and
//! duplicate bindings with the coded `E3004` *before* anything moves.
//! The registration itself is the app's macOS-only Carbon seam
//! (`HotKeyService.swift`, the real `RegisterEventHotKey` — CI's
//! `swift-client` job builds it; not runnable on this Linux sandbox).

use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

/// The plan lines this milestone pins (M98 T1/T3/A2).
const M98_T1: &str = "Register hotkeys via Carbon `RegisterEventHotKey`/modern API wrapper; \
     actions: open cockpit, palette, cycle project, jump alert, toggle mute, pause.";
const M98_T3: &str = "Export to config; expose equivalent Raycast hotkey instructions.";
const M98_A2: &str = "Conflicts are flagged before saving.";

/// The action ids the catalogue must carry (T1's six, the model's
/// vocabulary — the wire answers what the config vocabulary accepts).
const ACTIONS: &[&str] = &[
    "open_cockpit",
    "open_palette",
    "cycle_project",
    "jump_alert",
    "toggle_mute",
    "pause",
];

struct Rig {
    sock: PathBuf,
    user_config: PathBuf,
    _dir: tempfile::TempDir,
}

/// Starts the daemon on a scratch socket with the user config file pinned
/// into the session config — the M96 slice-3 rig (the shortcuts write
/// lands where the describe and `config.export` read back).
async fn spawn(tag: &str) -> anyhow::Result<Rig> {
    let fake = Arc::new(FakePlatform::new());
    let (tx, _) = tokio::sync::broadcast::channel(16);
    let dir = tempfile::Builder::new()
        .prefix(&format!("braid-m98-shortcuts-{tag}-"))
        .tempdir()?;
    let user_config = dir.path().join("config.toml");
    let mut config = BraidConfig::default();
    config.repos.root_dir = dir.path().join("repos").to_string_lossy().into_owned();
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

/// Opens the app session the shortcuts pane speaks on.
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

async fn describe(reader: &mut BufReader<UnixStream>) -> anyhow::Result<Value> {
    let reply = request(reader, "d", "shortcuts.describe", json!({})).await?;
    assert_eq!(reply["kind"], "response", "describe answers: {reply}");
    Ok(reply["result"].clone())
}

async fn set_binding(
    reader: &mut BufReader<UnixStream>,
    action: &str,
    accelerator: Option<&str>,
) -> anyhow::Result<Value> {
    let reply = request(
        reader,
        "s",
        "shortcuts.set",
        json!({
            "action": action,
            "accelerator": accelerator,
        }),
    )
    .await?;
    Ok(reply)
}

/// T1/T3/A1: the describe serves the six-action catalogue — each row with
/// its locale key (`shortcuts.action.<id>`, localized in all 14 daemon
/// catalogues below), its help sentence and its honest Raycast
/// instruction — plus the effective bindings (empty by default; the plan
/// ships no default bindings) and no problems.
#[tokio::test]
async fn describe_serves_the_action_catalogue() -> anyhow::Result<()> {
    let rig = spawn("catalogue").await?;
    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;
    let result = describe(&mut reader).await?;
    let actions = result["actions"].as_array().expect("actions array");
    assert_eq!(
        actions.len(),
        ACTIONS.len(),
        "{M98_T1} — the six main actions ride the wire"
    );
    for (row, id) in actions.iter().zip(ACTIONS) {
        assert_eq!(row["id"], json!(id));
        assert_eq!(
            row["label_key"],
            json!(format!("shortcuts.action.{id}")),
            "A1: every action carries its locale key"
        );
        assert!(
            row["help"].as_str().is_some_and(|h| !h.is_empty()),
            "the help sentence rides the row: {row}"
        );
        assert!(
            row["raycast_hint"].as_str().is_some_and(|h| !h.is_empty()),
            "{M98_T3} — the Raycast instruction rides the row: {row}"
        );
    }
    let bindings = result["bindings"].as_array().expect("bindings array");
    assert!(bindings.is_empty(), "no default bindings are invented");
    assert!(
        result["problems"].as_array().is_some_and(Vec::is_empty),
        "a clean section answers no problems"
    );
    Ok(())
}

/// T3: a binding lands in canonical form, reads back through the describe,
/// and the exported document carries the `[shortcuts]` section — export to
/// config over the real seam (the same document write `config.import`
/// persists through, so the file round-trips).
#[tokio::test]
async fn set_persists_reads_back_and_exports() -> anyhow::Result<()> {
    let rig = spawn("persist").await?;
    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;

    let reply = set_binding(&mut reader, "open_cockpit", Some("Cmd+Alt+C")).await?;
    assert_eq!(reply["kind"], "response", "set answers: {reply}");
    assert_eq!(
        reply["result"]["binding"],
        json!("Alt+Cmd+C"),
        "the canonical form is the read-back"
    );

    let result = describe(&mut reader).await?;
    let bindings = result["bindings"].as_array().expect("bindings array");
    assert_eq!(bindings.len(), 1, "exactly one binding after the set");
    assert_eq!(bindings[0]["action"], json!("open_cockpit"));
    assert_eq!(bindings[0]["accelerator"], json!("Alt+Cmd+C"));

    let export = request(&mut reader, "e", "config.export", json!({})).await?;
    let document = export["result"]["document"].as_str().expect("document");
    assert!(
        document.contains("[shortcuts.global]") && document.contains("open_cockpit"),
        "{M98_T3} — the exported document carries the section: {document}"
    );
    // The file the session pinned holds the same section (durable, not
    // just the layered view).
    let raw = std::fs::read_to_string(&rig.user_config)?;
    assert!(
        raw.contains("open_cockpit"),
        "the user file persists the binding: {raw}"
    );
    Ok(())
}

/// A2 (daemon half): unknown actions, grammar violations and duplicate
/// bindings are the coded `E3004` rejection — flagged before saving,
/// nothing moves (the describe still answers the pre-attempt state).
#[tokio::test]
async fn set_rejects_unknown_action_grammar_and_conflicts() -> anyhow::Result<()> {
    let rig = spawn("reject").await?;
    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;

    // Seed one binding the conflict attempts must not disturb.
    let reply = set_binding(&mut reader, "open_cockpit", Some("Alt+Cmd+C")).await?;
    assert_eq!(reply["kind"], "response", "the seed binding lands");

    for (action, accelerator) in [
        ("m97_ghost", Some("Cmd+K")),
        ("open_cockpit", Some("Cmd+F20")),
        ("open_cockpit", Some("bare")),
    ] {
        let reply = set_binding(&mut reader, action, accelerator).await?;
        assert_eq!(reply["kind"], "error", "rejection answers: {reply}");
        assert_eq!(reply["error"]["code"], json!(3004), "coded E3004: {reply}");
        assert!(
            reply["error"]["message"]
                .as_str()
                .is_some_and(|m| m.contains("valid: ")),
            "the rejection lists the valid vocabulary: {reply}"
        );
    }

    // The conflict: `pause` bound to an accelerator `open_cockpit` already
    // holds — flagged before saving (A2), nothing moves.
    let reply = set_binding(&mut reader, "pause", Some("Cmd+Alt+C")).await?;
    assert_eq!(
        reply["kind"], "error",
        "the conflict answers an error: {reply}"
    );
    assert_eq!(reply["error"]["code"], json!(3004), "{M98_A2}");
    assert!(
        reply["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("open_cockpit")),
        "the conflict names the colliding action: {reply}"
    );

    let result = describe(&mut reader).await?;
    let bindings = result["bindings"].as_array().expect("bindings array");
    assert_eq!(bindings.len(), 1, "the rejected attempts moved nothing");
    assert_eq!(bindings[0]["action"], json!("open_cockpit"));
    Ok(())
}

/// A binding removal takes the key out of the document (defaults inherit
/// through the layering) and the read-back answers `null` honestly.
#[tokio::test]
async fn set_removes_a_binding_and_reads_back_null() -> anyhow::Result<()> {
    let rig = spawn("remove").await?;
    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;

    let reply = set_binding(&mut reader, "toggle_mute", Some("Alt+Cmd+M")).await?;
    assert_eq!(reply["result"]["binding"], json!("Alt+Cmd+M"));
    let reply = set_binding(&mut reader, "toggle_mute", None).await?;
    assert_eq!(reply["kind"], "response", "removal answers: {reply}");
    assert_eq!(
        reply["result"]["binding"],
        Value::Null,
        "the removed binding reads back null"
    );
    let result = describe(&mut reader).await?;
    assert!(
        result["bindings"].as_array().is_some_and(Vec::is_empty),
        "the section is back to its default"
    );
    // A removal of a never-bound action is the same honest answer.
    let reply = set_binding(&mut reader, "pause", None).await?;
    assert_eq!(reply["result"]["binding"], Value::Null);
    Ok(())
}

/// The describe surfaces the section's validation problems (the pane's
/// live-validation surface): a hand-written binding that violates the
/// grammar is reported, not silently ignored (INV-15).
#[tokio::test]
async fn describe_surfaces_section_problems() -> anyhow::Result<()> {
    let rig = spawn("problems").await?;
    std::fs::write(
        &rig.user_config,
        "schema_version = 2\n\n[shortcuts.global]\n\"open_cockpit\" = \"Cmd+F20\"\n",
    )?;
    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;
    let result = describe(&mut reader).await?;
    let problems = result["problems"].as_array().expect("problems array");
    assert!(
        problems.iter().any(|p| p
            .as_str()
            .is_some_and(|p| p.contains("open_cockpit") && p.contains("F20"))),
        "the grammar violation is reported: {problems:?}"
    );
    Ok(())
}

/// A1: every action's locale key resolves in all 14 daemon catalogues —
/// the INV-07 discipline (the same walk M97's `remedy.tcc.stale` rode).
#[test]
fn action_label_keys_are_localized_in_every_catalogue() {
    let locales_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("locales");
    let mut checked = 0_usize;
    let entries = std::fs::read_dir(&locales_dir).expect("the locales dir exists");
    for entry in entries {
        let path = entry.expect("entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("yml") {
            continue;
        }
        checked += 1;
        let raw = std::fs::read_to_string(&path).expect("catalogue readable");
        for id in ACTIONS {
            let key = format!("shortcuts.action.{id}:");
            assert!(
                raw.lines().any(|line| line.trim_start().starts_with(&key)),
                "locale {} carries {key}",
                path.display()
            );
        }
    }
    assert_eq!(
        checked, 14,
        "the 14 supported locales (M122 wave 1, AGENTS.md §5) all carry the keys"
    );
}
