//! M57 — Terminal focus integration and multiplexer awareness
//! (`docs/milestones/M57.md`).
//!
//! Pins the roadmap acceptance criteria verbatim so reviewers can verify
//! plan-fidelity:
//!
//! > **A1.** For Terminal.app, iTerm2, kitty and WezTerm, focusing a
//! > session raises the correct tab/pane in e2e tests (real apps on a
//! > macOS runner or scripted fakes).
//! > **A2.** Unsupported terminals fall back gracefully with a clear
//! > tooltip.
//!
//! plus the T4 wire-up: "User-configurable preferred terminal (replaces
//! the hard-coded Terminal.app)". The tests drive the real daemon (actor
//! system + protocol v2 server) on the deterministic fake platform: the
//! `terminal.focus` route, the configured-terminal open path and the
//! `config.set` validation (E3003).

use braid_daemon::RegistryHandle;
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

fn scratch(tag: &str) -> anyhow::Result<(PathBuf, tempfile::TempDir)> {
    let dir = tempfile::Builder::new()
        .prefix(&format!("braid-m57-{tag}-"))
        .tempdir()?;
    Ok((dir.path().to_path_buf(), dir))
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

/// Starts the daemon against `config`, the fake platform returned for
/// assertions, and serves protocol v2 on a scratch socket.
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

fn config_with_terminal(root: &Path, terminal: &str) -> BraidConfig {
    let mut config = BraidConfig::default();
    config.repos.root_dir = root.to_string_lossy().into_owned();
    config.terminals.default = terminal.to_string();
    config
}

/// M57 A1 (`docs/milestones/M57.md`): "For Terminal.app, iTerm2, kitty and
/// `WezTerm`, focusing a session raises the correct tab/pane in e2e tests
/// (real apps on a macOS runner or scripted fakes)." The scripted fake
/// answers ``kitty @ ls``; the daemon resolves the configured terminal's
/// driver, maps the tty to the window id and records the raise.
#[tokio::test]
async fn terminal_focus_raises_the_configured_terminal_session() -> anyhow::Result<()> {
    let (root, _keep) = scratch("a1-kitty")?;
    let rig = spawn("a1-kitty", config_with_terminal(&root, "kitty")).await?;
    rig.fake
        .activator
        .push_terminal_query_output(Ok(r#"{"tabs":[{"id":1,"windows":[{"id":31,"foreground_processes":[{"pid":9,"tty":"/dev/ttys007"}]}]}]}"#.to_string()));

    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;
    let reply = request(
        &mut reader,
        "f1",
        "terminal.focus",
        json!({"tty": "/dev/ttys007"}),
    )
    .await?;
    assert_eq!(reply["kind"], "response", "focus accepted: {reply}");
    assert_eq!(
        reply["result"]["terminal_id"], "kitty",
        "the configured terminal's driver ran: {reply}"
    );
    assert_eq!(
        reply["result"]["session_targeted"], true,
        "the session itself was raised (INV-15 honest state)"
    );
    assert_eq!(
        rig.fake.activator.focused_terminal_sessions(),
        vec![vec![
            "kitty".to_string(),
            "@".to_string(),
            "focus-window".to_string(),
            "--match".to_string(),
            "id:31".to_string(),
        ]],
    );
    Ok(())
}

/// M57 A1 (scripted fake, `AppleScript` driver): the default terminal
/// raises the tab by tty without a query phase.
#[tokio::test]
async fn terminal_focus_applescript_driver_skips_the_query() -> anyhow::Result<()> {
    let (root, _keep) = scratch("a1-applescript")?;
    let rig = spawn(
        "a1-applescript",
        config_with_terminal(&root, "terminal-app"),
    )
    .await?;

    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;
    let reply = request(
        &mut reader,
        "f1",
        "terminal.focus",
        json!({"tty": "/dev/ttys003"}),
    )
    .await?;
    assert_eq!(reply["kind"], "response", "{reply}");
    assert_eq!(
        rig.fake.activator.captured_terminal_queries(),
        Vec::<Vec<String>>::new()
    );
    let raised = &rig.fake.activator.focused_terminal_sessions()[0];
    assert_eq!(raised[0], "osascript");
    assert!(raised[2].contains("/dev/ttys003"));
    Ok(())
}

/// M57 A2: "Unsupported terminals fall back gracefully with a clear
/// tooltip." When the query cannot find (or cannot ask about) the session,
/// the daemon degrades to an app activation and answers with the honest
/// degraded report instead of claiming a pane raise (INV-15).
#[tokio::test]
async fn terminal_focus_degrades_to_app_activation_when_the_query_misses() -> anyhow::Result<()> {
    let (root, _keep) = scratch("a2-miss")?;
    let rig = spawn("a2-miss", config_with_terminal(&root, "kitty")).await?;
    rig.fake
        .activator
        .push_terminal_query_output(Ok("[]".to_string()));

    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;
    let reply = request(
        &mut reader,
        "f1",
        "terminal.focus",
        json!({"tty": "/dev/ttys999"}),
    )
    .await?;
    assert_eq!(reply["kind"], "response", "the miss degrades: {reply}");
    assert_eq!(reply["result"]["session_targeted"], false);
    assert_eq!(
        rig.fake.activator.focused_terminal_sessions(),
        vec![vec![
            "open".to_string(),
            "-a".to_string(),
            "net.kovidgoyal.kitty".to_string(),
        ]],
    );
    Ok(())
}

/// M57 T4: "User-configurable preferred terminal (replaces the hard-coded
/// Terminal.app)" — `repo.open` with `target: "terminal"` launches the
/// configured terminal's bundle, and an unknown configured id is rejected
/// with the coded `E3003` (never a silent fallback, M59 A1 pattern).
#[tokio::test]
async fn repo_open_uses_the_configured_terminal_and_unknown_ids_reject() -> anyhow::Result<()> {
    let (root, _keep) = scratch("t4-open")?;
    let rig = spawn("t4-open", config_with_terminal(&root, "ghostty")).await?;

    // A real repository inside the configured root (M66-style fixture).
    let repo = root.join("demo");
    std::fs::create_dir_all(&repo)?;
    let init = std::process::Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(&repo)
        .output()?;
    assert!(init.status.success(), "git init fixture failed");

    rig.registry
        .open_target(repo.canonicalize()?, false)
        .await?;
    assert_eq!(
        rig.fake.activator.focused_terminal_sessions(),
        vec![vec![
            "open".to_string(),
            "-a".to_string(),
            "com.mitchellh.ghostty".to_string(),
            repo.canonicalize()?.to_string_lossy().into_owned(),
        ]],
        "the configured terminal opens the repo — Terminal.app is no longer hard-coded"
    );

    // An unknown configured terminal is rejected with E3003 through the
    // coded-error path (config.set validation).
    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;
    let reply = request(
        &mut reader,
        "c1",
        "config.set",
        json!({"terminal": "not-a-terminal"}),
    )
    .await?;
    assert_eq!(reply["kind"], "error", "{reply}");
    let message = reply["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("E3003") && message.contains("not-a-terminal"),
        "the rejection carries the coded error: {message}"
    );

    // A registry id validates.
    let reply = request(
        &mut reader,
        "c2",
        "config.set",
        json!({"terminal": "iterm2"}),
    )
    .await?;
    assert_eq!(reply["kind"], "response", "registry id accepted: {reply}");
    Ok(())
}

/// M209 A1/T2 (`docs/milestones/M209.md`) — "A remote agent session appears
/// with the correct local terminal and repo alias." / "Terminal focus for SSH
/// sessions (focus the local terminal tab hosting the SSH connection)": the
/// daemon classifies its M53 process sweep into `ssh <host>` sessions, so a
/// `terminal.focus` addressed by `remote_host` raises the local tab hosting
/// that SSH connection — no tty or pid needed. A host with no local SSH
/// session is an honest `E3004` (INV-15), never a fake success.
#[tokio::test]
async fn terminal_focus_resolves_the_remote_host_ssh_session() -> anyhow::Result<()> {
    let (root, _keep) = scratch("m209-remote")?;
    let rig = spawn("m209-remote", config_with_terminal(&root, "kitty")).await?;

    // The M53-style sweep: one `ssh buildbot.lab` tab among noise.
    rig.fake.processes.set_samples(vec![
        crate_process(41, Some("/dev/ttys040"), &["vim", "notes.md"]),
        crate_process(900, Some("/dev/ttys042"), &["ssh", "buildbot.lab"]),
        crate_process(901, Some("/dev/ttys043"), &["ssh", "gpu-box"]),
        crate_process(902, None, &["ssh-agent"]),
    ]);
    // The kitty driver's scripted query answer: the SSH tab's window.
    rig.fake
        .activator
        .push_terminal_query_output(Ok(r#"{"tabs":[{"id":1,"windows":[{"id":42,"foreground_processes":[{"pid":900,"tty":"/dev/ttys042"}]}]}]}"#.to_string()));

    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;
    let reply = request(
        &mut reader,
        "f1",
        "terminal.focus",
        json!({"remote_host": "buildbot.lab"}),
    )
    .await?;
    assert_eq!(reply["kind"], "response", "remote focus resolved: {reply}");
    assert_eq!(
        reply["result"]["terminal_id"], "kitty",
        "the configured terminal's driver ran: {reply}"
    );
    assert_eq!(
        reply["result"]["session_targeted"], true,
        "the SSH tab itself was raised"
    );
    assert_eq!(
        rig.fake.activator.focused_terminal_sessions(),
        vec![vec![
            "kitty".to_string(),
            "@".to_string(),
            "focus-window".to_string(),
            "--match".to_string(),
            "id:42".to_string(),
        ]],
        "the raise targeted the tab hosting `ssh buildbot.lab` (via the sweep-resolved tty)"
    );

    // Honest miss: no local SSH session for the host — coded refusal.
    let reply = request(
        &mut reader,
        "f2",
        "terminal.focus",
        json!({"remote_host": "lonely.lab"}),
    )
    .await?;
    assert_eq!(reply["kind"], "error", "the miss refuses: {reply}");
    assert_eq!(
        reply["error"]["code"], 3004,
        "the miss is the coded params violation: {reply}"
    );
    let message = reply["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("lonely.lab"),
        "the refusal names the host: {message}"
    );
    assert_eq!(
        rig.fake.activator.focused_terminal_sessions().len(),
        1,
        "no spawn happened for the unknown host"
    );
    Ok(())
}

/// Builds one process-sweep sample for the fake platform (M53 shape).
fn crate_process(pid: u32, tty: Option<&str>, args: &[&str]) -> braid_platform::ProcessSample {
    braid_platform::ProcessSample {
        pid,
        ppid: 1,
        uid: 501,
        exe_path: None,
        args: args.iter().map(|arg| (*arg).to_string()).collect(),
        cwd: None,
        tty: tty.map(std::string::ToString::to_string),
    }
}

/// M57 A2/INV-11: a hostile tty is rejected before any spawn; a session
/// without any addressable target is a params violation (`E3004`).
#[tokio::test]
async fn terminal_focus_rejects_hostile_and_empty_targets() -> anyhow::Result<()> {
    let (root, _keep) = scratch("a2-hostile")?;
    let rig = spawn("a2-hostile", config_with_terminal(&root, "terminal-app")).await?;

    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;
    let reply = request(
        &mut reader,
        "f1",
        "terminal.focus",
        json!({"tty": "/dev/ttys001; rm -rf ~"}),
    )
    .await?;
    assert_eq!(reply["kind"], "error", "hostile tty rejected: {reply}");
    assert!(
        rig.fake.activator.focused_terminal_sessions().is_empty(),
        "no spawn happened for a hostile tty (INV-11)"
    );

    let reply = request(&mut reader, "f2", "terminal.focus", json!({})).await?;
    assert_eq!(reply["kind"], "error", "no target at all rejected: {reply}");
    Ok(())
}
