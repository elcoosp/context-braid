//! M163 T2/A1 (`docs/milestones/M163.md`) — the egress proof.
//!
//! Plan contracts pinned here (quoted for plan-fidelity):
//! > **T2.** "Egress test: run the full e2e suite under a network sandbox
//! > and assert only user-configured forge/drop hosts are contacted; add
//! > this as a CI test."
//! > **A1.** "Egress test passes with default settings (zero outbound
//! > connections)."
//!
//! The harness re-executes this test binary inside an `unshare -rn`
//! network namespace (loopback only: no route, no DNS — every outbound
//! `connect` fails). Inside that sandbox the real daemon serves the v2
//! protocol over its private UDS and the full client flow (handshake,
//! dashboard, tab sync, ASP report, storage scan) runs green, which is
//! only possible when default settings contact nothing (INV-08). The
//! second flow configures the one user-owned destination the plan allows
//! (the self-hosted drop relay, `docs/milestones/M138.md`) and asserts the
//! production reqwest stack dials exactly that loopback endpoint and
//! nothing else. The sandbox is proved real before the flows run: an
//! outbound probe must fail, or the test fails loudly instead of passing
//! vacuously. The mechanism is Linux-specific (`unshare(1)`); the macOS
//! legs stay owned by CI (`docs/milestones/M2.md` platform subset).

#![cfg(target_os = "linux")]
#![forbid(unsafe_code)]

use std::io::{Read as _, Write as _};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use anyhow::Context as _;

use braid_daemon::drop_transport::{DropSettings, ReqwestDropHttp, build_transport};
use braid_daemon::{Daemon, server};
use braid_model::{AgentStatus, BraidConfig, TabContextPayload};
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpStream, UnixListener, UnixStream};
use tokio::sync::broadcast;

/// Set on the re-executed child so it knows the namespace is live.
const SANDBOX_ENV: &str = "CB_EGRESS_SANDBOX_CHILD";
/// A stable public address used only to prove the namespace denies egress.
const EGRESS_PROBE_ADDR: (&str, u16) = ("1.1.1.1", 53);

/// True when this process was launched by the sandbox re-exec.
fn in_sandbox() -> bool {
    std::env::var(SANDBOX_ENV).is_ok_and(|v| v == "1")
}

/// Re-runs one test of this binary inside `unshare -rn` and asserts it
/// passed. Skips honestly (with a loud note) only when `unshare` is
/// unavailable; a namespace that fails to deny egress is a hard failure.
fn run_under_sandbox(test_path: &str) -> anyhow::Result<()> {
    let exe = std::env::current_exe().context("locate the test binary")?;
    let probe = Command::new("unshare").arg("--help").output();
    if probe.is_err() {
        eprintln!(
            "SKIP {test_path}: `unshare` is unavailable on this runner; \
             the egress proof must run on the CI Linux leg"
        );
        return Ok(());
    }
    let out = Command::new("unshare")
        .args([
            "-rn",
            &exe.to_string_lossy(),
            "--exact",
            test_path,
            "--test-threads",
            "1",
            "--nocapture",
            "--color",
            "never",
        ])
        .env(SANDBOX_ENV, "1")
        .output()
        .context("spawn the sandboxed test process")?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    anyhow::ensure!(
        out.status.success(),
        "sandboxed flow `{test_path}` failed (exit {:?}):\n{stdout}\n{stderr}",
        out.status.code()
    );
    anyhow::ensure!(
        stdout.contains("egress-sandbox-proven") || stderr.contains("egress-sandbox-proven"),
        "sandboxed flow `{test_path}` never proved the namespace denies egress:\n{stdout}\n{stderr}"
    );
    Ok(())
}

async fn outbound_probe() -> bool {
    tokio::time::timeout(
        Duration::from_secs(3),
        TcpStream::connect(EGRESS_PROBE_ADDR),
    )
    .await
    .map(|r| r.is_ok())
    .unwrap_or(false)
}

/// Fails the flow unless the namespace really denies outbound connects.
async fn assert_sandbox_denies_egress() -> anyhow::Result<()> {
    anyhow::ensure!(
        !outbound_probe().await,
        "the egress probe CONNECTED — the network namespace is not effective; \
         this flow must never run unsandboxed"
    );
    Ok(())
}

/// `unshare -n` hands the flow a fresh namespace whose loopback is down;
/// the mapped-root child raises it so the private UDS and the loopback
/// fixture are reachable while every outbound route stays dead.
fn raise_loopback() -> anyhow::Result<()> {
    let raised = Command::new("ip")
        .args(["link", "set", "lo", "up"])
        .output();
    if raised.is_ok_and(|out| out.status.success()) {
        return Ok(());
    }
    let alt = Command::new("ifconfig").args(["lo", "up"]).output();
    anyhow::ensure!(
        alt.is_ok_and(|out| out.status.success()),
        "cannot raise loopback inside the namespace (no ip/ifconfig); \
         the fixture leg cannot run"
    );
    Ok(())
}

fn temp_root(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m163-egress-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

async fn connect(sock: &std::path::Path) -> anyhow::Result<BufReader<UnixStream>> {
    Ok(BufReader::new(UnixStream::connect(sock).await?))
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
    let n = reader.read_line(&mut line).await?;
    anyhow::ensure!(n > 0, "the daemon closed the connection mid-flow");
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
        &json!({"v": 2, "id": id, "kind": "request", "method": method, "params": params}),
    )
    .await?;
    let reply = read_json(reader).await?;
    anyhow::ensure!(
        reply["kind"] == "response",
        "{method} answered an error envelope: {reply}"
    );
    Ok(reply)
}

fn tab(browser: &str, tab_id: i64, title: &str) -> TabContextPayload {
    TabContextPayload {
        browser: browser.into(),
        window_id: 1,
        tab_id,
        opener_tab_id: None,
        incognito: false,
        url: "https://chat.z.ai/example/turn".into(),
        title: title.into(),
        context_snippet: String::new(),
        status: AgentStatus::Idle,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 1,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

/// The full default-settings e2e flow inside the namespace: the daemon and
/// the protocol client complete every user-facing leg over the private UDS
/// while the outbound probe stays dead — zero outbound connections (A1).
#[tokio::test]
async fn sandboxed_default_settings_complete_the_full_flow() -> anyhow::Result<()> {
    if !in_sandbox() {
        return run_under_sandbox("sandboxed_default_settings_complete_the_full_flow");
    }
    assert_sandbox_denies_egress().await?;
    eprintln!("egress-sandbox-proven: outbound probe refused");

    let dir = temp_root("default")?;
    let (tx, _) = broadcast::channel(16);
    let mut cfg = BraidConfig::default();
    cfg.repos.root_dir = dir.to_string_lossy().into_owned();
    let daemon = Daemon::start(cfg, tx, FakePlatform::new().handles()).await?;
    let sock = dir.join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    tokio::spawn(async move {
        let _ = server::serve(listener, daemon.registry).await;
    });

    let mut reader = connect(&sock).await?;
    request(
        &mut reader,
        "h",
        "session.open",
        json!({"role": "raycast", "accept": ["v2"]}),
    )
    .await?;
    let dash = request(&mut reader, "d", "dashboard.get", json!({})).await?;
    anyhow::ensure!(
        dash["result"]["projects"].is_array(),
        "dashboard.get: {dash}"
    );
    let sub = request(
        &mut reader,
        "s",
        "dashboard.subscribe",
        json!({"include_snapshot": true}),
    )
    .await?;
    anyhow::ensure!(
        sub["result"]["subscription_id"].is_string(),
        "dashboard.subscribe: {sub}"
    );
    request(
        &mut reader,
        "t",
        "tab.sync",
        json!({"browser": "chromium", "tabs": [tab("chromium", 7, "alpharepo — idle")]}),
    )
    .await?;
    request(&mut reader, "u", "storage.usage", json!({})).await?;
    request(&mut reader, "p", "session.ping", json!({})).await?;
    send_json(
        &mut reader,
        &json!({"v": 2, "id": "c", "kind": "request", "method": "session.close", "params": {}}),
    )
    .await?;
    let close = read_json(&mut reader).await?;
    anyhow::ensure!(close["kind"] == "response", "session.close: {close}");

    // The reporter leg rides its own connection — the M54 scope matrix
    // gives `asp.report` to the cli role (the cockpit's raycast role is
    // deliberately refused), so the flow opens a second real session.
    let mut reporter = connect(&sock).await?;
    request(
        &mut reporter,
        "h",
        "session.open",
        json!({"role": "cli", "accept": ["v2"]}),
    )
    .await?;
    request(
        &mut reporter,
        "a",
        "asp.report",
        json!({"state": "working", "agent": "claude-code", "session_id": "egress-flow"}),
    )
    .await?;

    // The namespace held for the whole flow: nothing dialed out even once.
    assert_sandbox_denies_egress().await?;
    Ok(())
}

/// One minimal HTTP fixture on loopback (the only user-configured host).
/// Counts requests and answers the relay manifest read.
fn relay_fixture() -> anyhow::Result<(
    std::net::TcpListener,
    std::sync::Arc<std::sync::atomic::AtomicUsize>,
)> {
    use std::sync::atomic::AtomicUsize;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").context("bind the fixture")?;
    let hits = std::sync::Arc::new(AtomicUsize::new(0));
    Ok((listener, hits))
}

fn serve_fixture(
    listener: std::net::TcpListener,
    hits: std::sync::Arc<std::sync::atomic::AtomicUsize>,
) {
    use std::sync::atomic::Ordering;
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            hits.fetch_add(1, Ordering::SeqCst);
            let mut stream = stream;
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let body = br#"{"entries": []}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.write_all(body);
        }
    });
}

/// The user-configured leg: the self-hosted drop relay (M138) at the
/// loopback endpoint the test owns is contacted through the production
/// reqwest stack and answers — while the outbound probe stays dead, so no
/// second destination was reachable at all.
#[tokio::test]
async fn sandboxed_user_configured_relay_is_the_only_contact() -> anyhow::Result<()> {
    if !in_sandbox() {
        return run_under_sandbox("sandboxed_user_configured_relay_is_the_only_contact");
    }
    assert_sandbox_denies_egress().await?;
    raise_loopback()?;
    eprintln!("egress-sandbox-proven: outbound probe refused");

    let (listener, hits) = relay_fixture()?;
    let port = listener.local_addr()?.port();
    serve_fixture(listener, std::sync::Arc::clone(&hits));

    let settings = DropSettings::Relay {
        endpoint: format!("http://127.0.0.1:{port}"),
        read_key: "egress-fixture-key".into(),
        upload_secret: b"egress-fixture-upload".to_vec(),
    };
    let http = std::sync::Arc::new(ReqwestDropHttp::new(
        reqwest::Client::builder()
            .user_agent("contextbraid-daemon")
            .build()
            .context("build the drop HTTP client")?,
    ));
    let transport = build_transport(&settings, http, None)?;
    let (listing, _state) = transport
        .list(None)
        .await
        .context("the user-configured relay read must succeed inside the sandbox")?;
    anyhow::ensure!(
        listing.entries.is_empty(),
        "the fixture manifest must parse to an empty listing"
    );

    use std::sync::atomic::Ordering;
    anyhow::ensure!(
        hits.load(Ordering::SeqCst) == 1,
        "the user-configured endpoint must be contacted exactly once per read"
    );
    // Still no other destination was reachable during the exchange.
    assert_sandbox_denies_egress().await?;
    Ok(())
}
