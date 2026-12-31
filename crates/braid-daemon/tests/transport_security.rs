//! M9 transport-security tests — capability scopes per role, peer-credential
//! audit and the explicit `E2001` refusal (`docs/milestones/M9.md`).
//!
//! Milestone acceptance criteria pinned here (quote for plan-fidelity):
//! - **M9 A2** — "The extension role cannot invoke `repo.open` or
//!   `config.set` (negative tests)." (see `extension_role_cannot_invoke_*`)
//! - **M9 T2** — "Verify `peer_cred()` uid == euid on every accepted
//!   connection; record peer pid and executable path for audit; refuse others
//!   with `E2001`." (see `peer_audit_*`, `peer_admission_*`)
//! - **M9 T3** — "Introduce capability scopes per role (e.g. extension:
//!   `tab.sync`, `tab.focus.ack`; raycast/cli/app: full read + user actions;
//!   plugin: declared set); enforce in the router." (the `*_role_*` family)
//!
//! A second-uid socket integration test (M9 A1) needs root to spawn a peer
//! under a different uid; the admission predicate is pinned fail-closed here
//! instead and the full test is listed as not-run in the PR description.

use braid_daemon::{Daemon, server::serve_with_session_config};
use braid_model::BraidConfig;
use braid_model::TabContextPayload;
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m9-sec-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

async fn daemon_with() -> anyhow::Result<Daemon> {
    let (tx, _) = broadcast::channel(16);
    Daemon::start(BraidConfig::default(), tx, FakePlatform::new().handles()).await
}

fn spawn_server(tag: &str, registry: braid_daemon::RegistryHandle) -> anyhow::Result<PathBuf> {
    let sock = temp_dir(tag)?.join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    tokio::spawn(async move {
        let _ =
            serve_with_session_config(listener, registry, braid_daemon::SessionConfig::default())
                .await;
    });
    Ok(sock)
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

/// REQ-013 handshake with an explicit role.
async fn handshake_as(reader: &mut BufReader<UnixStream>, role: &str) -> anyhow::Result<Value> {
    send_json(
        reader,
        &json!({
            "v": 2,
            "id": "h0",
            "kind": "request",
            "method": "session.open",
            "params": {"role": role, "accept": ["v2"]}
        }),
    )
    .await?;
    let reply = read_json(reader).await?;
    assert_eq!(reply["kind"], "response", "handshake must respond: {reply}");
    Ok(reply["result"].clone())
}

/// Sends one request and returns the raw reply envelope (no assertion on
/// outcome — the callers pin the authorization semantics).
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

fn sample_tab(window: i64, tab: i64) -> TabContextPayload {
    TabContextPayload {
        browser: "brave".into(),
        window_id: window,
        tab_id: tab,
        opener_tab_id: None,
        incognito: false,
        url: "https://chat.z.ai".into(),
        title: "m9 scope test".into(),
        context_snippet: String::new(),
        status: braid_model::AgentStatus::Idle,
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

/// M9 A2 + T3: the extension role may upload tab state but is denied
/// everything else — "extension: `tab.sync`, `tab.focus.ack`" — with the
/// `E2003` role-forbidden code.
#[tokio::test]
async fn extension_role_cannot_invoke_repo_open() -> anyhow::Result<()> {
    let sock = spawn_server("ext-repo-open", daemon_with().await?.registry.clone())?;
    let mut reader = connect(&sock).await?;
    handshake_as(&mut reader, "extension").await?;
    let reply = request(
        &mut reader,
        "r1",
        "repo.open",
        json!({"repo_path": "/tmp", "target": "editor"}),
    )
    .await?;
    assert_eq!(reply["kind"], "error", "repo.open must be denied: {reply}");
    assert_eq!(reply["error"]["code"], 2003, "E2003 expected: {reply}");
    Ok(())
}

/// M9 A2: `config.set` is a user-action-grade mutation, denied for extensions.
#[tokio::test]
async fn extension_role_cannot_invoke_config_set() -> anyhow::Result<()> {
    let sock = spawn_server("ext-config-set", daemon_with().await?.registry.clone())?;
    let mut reader = connect(&sock).await?;
    handshake_as(&mut reader, "extension").await?;
    let reply = request(
        &mut reader,
        "r2",
        "config.set",
        json!({"auto_download_zip": false}),
    )
    .await?;
    assert_eq!(reply["kind"], "error", "config.set must be denied: {reply}");
    assert_eq!(reply["error"]["code"], 2003, "E2003 expected: {reply}");
    Ok(())
}

/// M9 T3: the extension scope is sensing-only — no dashboard reads either
/// ("raycast/cli/app: full read" implies the extension does not read).
#[tokio::test]
async fn extension_role_cannot_read_dashboards() -> anyhow::Result<()> {
    let sock = spawn_server("ext-dashboard", daemon_with().await?.registry.clone())?;
    let mut reader = connect(&sock).await?;
    handshake_as(&mut reader, "extension").await?;
    let denied = request(&mut reader, "r3", "dashboard.get", json!({})).await?;
    assert_eq!(
        denied["error"]["code"], 2003,
        "dashboard.get must be denied for extensions: {denied}"
    );
    // The sensing capability itself keeps working on the same session.
    let allowed = request(
        &mut reader,
        "r4",
        "tab.sync",
        json!({"browser": "brave", "tabs": [serde_json::to_value(sample_tab(1, 7))?]}),
    )
    .await?;
    assert_eq!(
        allowed["kind"], "response",
        "tab.sync must stay allowed for extensions: {allowed}"
    );
    // tab.notify_focused ("tab.focus.ack" in the plan) is also sensing.
    let ack = request(
        &mut reader,
        "r5",
        "tab.notify_focused",
        json!({"browser": "brave", "window_id": 1, "tab_id": 7}),
    )
    .await?;
    assert_eq!(
        ack["kind"], "response",
        "tab.notify_focused must stay allowed for extensions: {ack}"
    );
    Ok(())
}

/// M9 T3: the plugin role is the conservative declared set — read and
/// subscribe only, never user actions or config writes (generalizes the M7
/// REQ-012 `repo.*` rule).
#[tokio::test]
async fn plugin_role_reads_but_cannot_act() -> anyhow::Result<()> {
    let sock = spawn_server("plugin-act", daemon_with().await?.registry.clone())?;
    let mut reader = connect(&sock).await?;
    handshake_as(&mut reader, "plugin").await?;
    let denied = request(
        &mut reader,
        "p1",
        "repo.open",
        json!({"repo_path": "/tmp", "target": "editor"}),
    )
    .await?;
    assert_eq!(denied["error"]["code"], 2003, "repo.open denied: {denied}");
    let config_denied = request(
        &mut reader,
        "p2",
        "config.set",
        json!({"auto_download_zip": false}),
    )
    .await?;
    assert_eq!(
        config_denied["error"]["code"], 2003,
        "config.set denied for plugins: {config_denied}"
    );
    let allowed = request(&mut reader, "p3", "dashboard.get", json!({})).await?;
    assert_eq!(
        allowed["kind"], "response",
        "plugins keep read access: {allowed}"
    );
    Ok(())
}

/// M9 T3: raycast/cli/app keep the full read + user-action surface. The
/// `repo.open` denial must come from path validation (`E3001`), proving the
/// request reached the handler instead of being scope-refused.
#[tokio::test]
async fn raycast_role_keeps_full_read_and_user_actions() -> anyhow::Result<()> {
    let sock = spawn_server("raycast-full", daemon_with().await?.registry.clone())?;
    let mut reader = connect(&sock).await?;
    handshake_as(&mut reader, "raycast").await?;
    let reply = request(
        &mut reader,
        "f1",
        "repo.open",
        json!({"repo_path": "/definitely/not/a/repo-m9", "target": "editor"}),
    )
    .await?;
    assert_eq!(
        reply["error"]["code"], 3001,
        "full roles reach path validation, not the scope gate: {reply}"
    );
    let read = request(&mut reader, "f2", "dashboard.get", json!({})).await?;
    assert_eq!(read["kind"], "response", "full roles keep reads: {read}");
    let set = request(
        &mut reader,
        "f3",
        "config.set",
        json!({"auto_download_zip": false}),
    )
    .await?;
    assert_eq!(
        set["kind"], "response",
        "full roles keep config writes: {set}"
    );
    Ok(())
}

/// M9 T2: every accepted connection records a peer audit entry carrying the
/// peer pid, uid, executable path and admission decision (INV-13: the ring is
/// bounded, so the oldest entry falls off beyond the cap).
#[tokio::test]
async fn peer_audit_records_pid_and_executable_path() -> anyhow::Result<()> {
    let daemon = daemon_with().await?;
    let sock = spawn_server("audit-ring", daemon.registry.clone())?;
    let mut reader = connect(&sock).await?;
    handshake_as(&mut reader, "raycast").await?;
    // One round trip guarantees the accept path has run.
    request(&mut reader, "a1", "session.ping", json!({})).await?;
    let ring = daemon.registry.peer_audit_ring().await?;
    let self_entry = ring
        .iter()
        .find(|e| e.admitted)
        .ok_or_else(|| anyhow::anyhow!("the accepted connection must be audited"))?;
    assert_eq!(
        self_entry.pid,
        Some(std::process::id()),
        "peer pid recorded"
    );
    assert_eq!(
        self_entry.uid,
        Some(braid_platform::unix::process_uid()),
        "peer uid recorded"
    );
    assert!(
        self_entry.executable.is_some(),
        "the peer executable path is recorded when resolvable"
    );
    Ok(())
}

/// M9 T2: admission is fail-closed — unavailable peer credentials and foreign
/// uids are both refused with the spec-registered `E2001` peer-credential
/// mismatch code (M5 spec §9: "`2001` peer credential mismatch").
#[test]
fn peer_admission_is_fail_closed_with_e2001() {
    use braid_daemon::scopes::{Admission, decide_admission};
    let euid = braid_platform::unix::process_uid();
    assert_eq!(
        decide_admission(Some(euid), euid),
        Admission::Allow,
        "own uid is admitted"
    );
    let foreign = decide_admission(Some(euid + 1), euid);
    assert!(matches!(foreign, Admission::Refuse(2001)), "E2001 expected");
    let unavailable = decide_admission(None, euid);
    assert!(
        matches!(unavailable, Admission::Refuse(2001)),
        "unverifiable credentials must be refused, not allowed"
    );
    // The wire refusal carries the registry code so operators can grep for it.
    let refusal = braid_daemon::scopes::peer_refusal_line();
    assert!(
        refusal.contains("2001"),
        "refusal line cites E2001: {refusal}"
    );
    assert!(
        refusal.contains("peer credential mismatch"),
        "refusal line carries the spec meaning: {refusal}"
    );
}

/// M9 T2: the executable path of a live peer resolves (Linux `/proc` readlink;
/// best-effort `None` elsewhere).
#[test]
fn peer_executable_path_resolves_for_self() {
    #[cfg(target_os = "linux")]
    {
        let exe = braid_platform::unix::peer_executable_path(Some(std::process::id()));
        assert!(
            exe.as_ref().is_some_and(|p| p.exists()),
            "the running test binary has an /proc exe path: {exe:?}"
        );
    }
}
