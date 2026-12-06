//! M54 conformance tests — Agent Status Protocol (`docs/milestones/M54.md`).
//!
//! Test oracle: the acceptance criteria of `docs/milestones/M54.md` (ROADMAP.md
//! §7 Phase B). The plan lines each test pins are cited in its doc comment so
//! reviewers can verify plan-fidelity:
//!
//! - **M54 A1** — "A 5-line shell script drives a session through all states
//!   and is visible in the cockpit and notifications."
//!   (see `asp_report_drives_session_through_all_states_…`)
//! - **M54 A2** — "Rate limiting prevents a runaway reporter from affecting
//!   the daemon (load test)."
//!   (see `runaway_reporter_is_rate_limited_and_the_daemon_stays_responsive`)
//! - **M54 T3** — "Authenticate by peer uid and allow rate limiting; sessions
//!   expire by TTL if heartbeats stop."
//!   (see `asp_session_expires_when_heartbeats_stop`,
//!   `extension_role_is_denied_reporting`)
//! - **M54 T4** — "`docs/asp.md` and a conformance test kit" — this file is
//!   that kit; the wire shapes it asserts are the spec's examples.
//!
//! The ASP session TTL and rate budget used here mirror the spec constants
//! (`braid_daemon::asp::ASP_SESSION_TTL_MS`, `ASP_RATE_BURST`); the unit tests
//! in `asp.rs` pin the constants themselves.

use braid_daemon::{Daemon, RegistryHandle};
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

/// Spec constants mirrored from `docs/asp.md` §6 (limits) — the unit tests in
/// `asp.rs` assert the implementation constants match these values.
const SPEC_SESSION_TTL_MS: u64 = 60_000;
const SPEC_RATE_BURST: u32 = 30;

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m54-asp-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Repo name the fixtures match against (the scanner needs a real `.git`).
const REPO: &str = "alpharepo";

/// A daemon over the fake platform, a discovered repo under the repos root
/// and the fake platform handle (for clock control and notification checks).
struct Harness {
    registry: RegistryHandle,
    platform: FakePlatform,
    _repo_root: PathBuf,
    repo_path: PathBuf,
}

async fn harness(tag: &str) -> anyhow::Result<Harness> {
    let platform = FakePlatform::new();
    let repo_root = temp_dir(tag)?;
    let repo_path = repo_root.join(REPO);
    std::fs::create_dir_all(&repo_path)?;
    gix::init(&repo_path)?;
    let mut cfg = BraidConfig::default();
    cfg.repos.root_dir = repo_root.to_string_lossy().into_owned();
    // The A1 script holds each state for one report; the working-window
    // confirmation must not gate the demo, so the window is zero here. The
    // default budget is exercised by the sync tests (M0/M38) instead.
    cfg.notifications.min_working_ms = 0;
    let (tx, _) = broadcast::channel(16);
    let registry = Daemon::start(cfg, tx, platform.handles()).await?.registry;
    Ok(Harness {
        registry,
        platform,
        _repo_root: repo_root,
        repo_path,
    })
}

fn spawn_server(tag: &str, registry: RegistryHandle) -> anyhow::Result<PathBuf> {
    let sock = temp_dir(&format!("{tag}-sock"))?.join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    tokio::spawn(async move {
        let _ = braid_daemon::server::serve(listener, registry).await;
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
    let n = reader.read_line(&mut line).await?;
    anyhow::ensure!(n > 0, "the daemon closed the connection");
    Ok(serde_json::from_str(line.trim())?)
}

/// One request/response round trip with a fresh correlation id.
async fn rpc(
    reader: &mut BufReader<UnixStream>,
    method: &str,
    params: Value,
    id: u64,
) -> anyhow::Result<Value> {
    send_json(
        reader,
        &json!({
            "v": 2,
            "id": format!("asp-test-{id}"),
            "kind": "request",
            "method": method,
            "params": params,
        }),
    )
    .await?;
    read_json(reader).await
}

/// The `session.open` handshake every v2 connection performs first (REQ-014).
async fn open_session(reader: &mut BufReader<UnixStream>, role: &str) -> anyhow::Result<Value> {
    rpc(
        reader,
        "session.open",
        json!({ "role": role, "accept": ["v2"] }),
        0,
    )
    .await
}

/// One `asp.report` call with the spec's example payload shape.
async fn report(
    reader: &mut BufReader<UnixStream>,
    id: u64,
    state: &str,
    session_id: &str,
    extra: Value,
) -> anyhow::Result<Value> {
    let mut params = json!({
        "state": state,
        "agent": "claude-code",
        "session_id": session_id,
        "title": format!("task {session_id}"),
    });
    if let Some(object) = extra.as_object() {
        for (key, value) in object {
            params[key] = value.clone();
        }
    }
    rpc(reader, "asp.report", params, id).await
}

fn error_code(reply: &Value) -> u16 {
    reply
        .get("error")
        .and_then(|error| error.get("code"))
        .and_then(Value::as_u64)
        .and_then(|code| u16::try_from(code).ok())
        .unwrap_or(0)
}

/// The tabs the dashboard currently shows for one repo.
async fn dashboard_tabs(reader: &mut BufReader<UnixStream>, id: u64) -> anyhow::Result<Vec<Value>> {
    let reply = rpc(reader, "dashboard.get", json!({}), id).await?;
    let projects = reply
        .get("result")
        .and_then(|result| result.get("projects"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Ok(projects
        .iter()
        .flat_map(|project| {
            project
                .get("tabs")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        })
        .collect())
}

fn tabs_for_session(tabs: &[Value], title: &str) -> Vec<Value> {
    tabs.iter()
        .filter(|tab| {
            tab.get("title").and_then(Value::as_str) == Some(title)
                && tab.get("browser").and_then(Value::as_str) == Some("claude-code")
        })
        .cloned()
        .collect()
}

fn status_of(tab: &Value) -> String {
    tab.get("status")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// M54 A1 — "A 5-line shell script drives a session through all states and is
/// visible in the cockpit and notifications."
///
/// The script's reports are the `asp.report` calls below; cockpit visibility
/// is `dashboard.get` (what Raycast and `braid status` render) and
/// notification visibility is the platform notifier's recorded payloads.
///
/// The sequence respects the M38 status machine's hysteresis
/// (`docs/state-machine.md`: attention clears only through working/idle
/// evidence after the hold window, and completion never displaces attention),
/// so the script dwells ≥ 1.5 s per state — what a real session does anyway.
/// All four ASP states surface: working, idle, `needs_attention`, completed.
#[tokio::test]
async fn asp_report_drives_session_through_all_states_and_surfaces_everywhere() -> anyhow::Result<()>
{
    let h = harness("a1").await?;
    let sock = spawn_server("a1-sock", h.registry.clone())?;
    let mut reader = connect(&sock).await?;
    open_session(&mut reader, "cli").await?;

    // The demo script, line by line (each state held ≥ 1.5 s of fake time).
    let reply = report(
        &mut reader,
        1,
        "working",
        "s1",
        json!({ "repo": h.repo_path }),
    )
    .await?;
    let result = reply
        .get("result")
        .ok_or_else(|| anyhow::anyhow!("asp.report failed: {reply}"))?;
    assert_eq!(
        result.get("accepted").and_then(Value::as_bool),
        Some(true),
        "the working report is accepted"
    );

    // Cockpit visibility: the session is a tab of its repo with the agent id
    // as the browser and the mapped status.
    let tabs = dashboard_tabs(&mut reader, 2).await?;
    let mine = tabs_for_session(&tabs, "task s1");
    assert_eq!(mine.len(), 1, "the ASP session is visible in the cockpit");
    assert_eq!(status_of(&mine[0]), "working");
    let expected_url = format!("file://{}", h.repo_path.display());
    assert_eq!(
        mine[0].get("url").and_then(Value::as_str),
        Some(expected_url.as_str()),
        "the tab carries the repo location"
    );

    // idle (state 2 of 4) after the hold window.
    h.platform.clock.advance(2_000);
    let _ = report(&mut reader, 3, "idle", "s1", json!({})).await?;
    let tabs = dashboard_tabs(&mut reader, 4).await?;
    assert_eq!(status_of(&tabs_for_session(&tabs, "task s1")[0]), "idle");

    // Back to working, then needs_attention (state 3 of 4) — the payload the
    // user sees as a notification.
    h.platform.clock.advance(2_000);
    let _ = report(&mut reader, 5, "working", "s1", json!({})).await?;
    h.platform.clock.advance(2_000);
    let reply = report(&mut reader, 6, "needs_attention", "s1", json!({})).await?;
    assert_eq!(
        reply
            .get("result")
            .and_then(|r| r.get("accepted"))
            .and_then(Value::as_bool),
        Some(true)
    );
    let recorded = h.platform.notifier.recorded();
    assert!(
        recorded.iter().any(|payload| payload.repo_name == REPO),
        "needs_attention surfaces as a notification, got {recorded:?}"
    );
    let tabs = dashboard_tabs(&mut reader, 7).await?;
    assert_eq!(
        status_of(&tabs_for_session(&tabs, "task s1")[0]),
        "needs_attention"
    );

    // The attention resolves through work, then completed (state 4 of 4).
    h.platform.clock.advance(2_000);
    let _ = report(&mut reader, 8, "working", "s1", json!({})).await?;
    h.platform.clock.advance(2_000);
    let _ = report(&mut reader, 9, "completed", "s1", json!({})).await?;
    let tabs = dashboard_tabs(&mut reader, 10).await?;
    assert_eq!(
        status_of(&tabs_for_session(&tabs, "task s1")[0]),
        "completed"
    );

    // The sticky location hint: reports 3-9 omitted `repo`, the session kept
    // its first-reported location.
    let tabs = dashboard_tabs(&mut reader, 11).await?;
    assert_eq!(
        tabs_for_session(&tabs, "task s1")[0]
            .get("url")
            .and_then(Value::as_str),
        Some(expected_url.as_str()),
        "the session's location hint is sticky across reports"
    );
    Ok(())
}

/// M54 T3 — "sessions expire by TTL if heartbeats stop": a session that stops
/// reporting is swept, its cockpit tab is closed, and a fresh session starts
/// clean.
#[tokio::test]
async fn asp_session_expires_when_heartbeats_stop() -> anyhow::Result<()> {
    let h = harness("ttl").await?;
    let sock = spawn_server("ttl-sock", h.registry.clone())?;
    let mut reader = connect(&sock).await?;
    open_session(&mut reader, "cli").await?;

    let _ = report(
        &mut reader,
        1,
        "working",
        "s1",
        json!({ "repo": h.repo_path }),
    )
    .await?;
    let tabs = dashboard_tabs(&mut reader, 2).await?;
    assert_eq!(tabs_for_session(&tabs, "task s1").len(), 1);

    // The heartbeats stop: past the session TTL the next report sweeps s1.
    h.platform.clock.advance(SPEC_SESSION_TTL_MS + 1_000);
    let _ = report(
        &mut reader,
        3,
        "working",
        "s2",
        json!({ "repo": h.repo_path }),
    )
    .await?;
    let tabs = dashboard_tabs(&mut reader, 4).await?;
    assert!(
        tabs_for_session(&tabs, "task s1").is_empty(),
        "the expired session's tab is closed"
    );
    assert_eq!(tabs_for_session(&tabs, "task s2").len(), 1);
    Ok(())
}

/// M54 A2 — "Rate limiting prevents a runaway reporter from affecting the
/// daemon (load test)": the burst budget is enforced with the registry's
/// `E4005`, and the daemon keeps serving other methods at full latency.
#[tokio::test]
async fn runaway_reporter_is_rate_limited_and_the_daemon_stays_responsive() -> anyhow::Result<()> {
    let h = harness("a2").await?;
    let sock = spawn_server("a2-sock", h.registry.clone())?;
    let mut reader = connect(&sock).await?;
    open_session(&mut reader, "cli").await?;

    let mut limited = 0_u32;
    let mut accepted = 0_u32;
    for index in 0..(SPEC_RATE_BURST * 4) {
        let reply = report(
            &mut reader,
            u64::from(index) + 1,
            "working",
            "s1",
            json!({}),
        )
        .await?;
        if error_code(&reply) == 4005 {
            limited += 1;
        } else {
            accepted += 1;
            assert!(
                reply.get("result").is_some(),
                "non-limited reports succeed: {reply}"
            );
        }
    }
    assert!(
        limited > 0,
        "the burst budget limits the runaway reporter (accepted {accepted})"
    );
    assert_eq!(
        accepted, SPEC_RATE_BURST,
        "exactly the burst budget is accepted before the first refusal"
    );

    // A2's point: the daemon itself is unaffected — reads still answer.
    let reply = rpc(&mut reader, "dashboard.get", json!({}), 9_999).await?;
    assert!(reply.get("result").is_some(), "dashboard.get still works");
    // And the clock restores the budget (token refill), so the reporter
    // recovers without reconnecting.
    h.platform.clock.advance(SPEC_SESSION_TTL_MS);
    let reply = report(&mut reader, 20_000, "idle", "s1", json!({})).await?;
    assert!(
        reply.get("result").is_some(),
        "the budget refills over time: {reply}"
    );
    Ok(())
}

/// M54 T3 — "Authenticate by peer uid": reporting is a reporter capability
/// (M9 T3 scope matrix); the extension role cannot report, and a
/// handshake-less session is denied like any capability-gated method.
#[tokio::test]
async fn extension_role_is_denied_reporting() -> anyhow::Result<()> {
    let h = harness("scope").await?;
    let sock = spawn_server("scope-sock", h.registry.clone())?;
    let mut reader = connect(&sock).await?;
    open_session(&mut reader, "extension").await?;
    let reply = report(&mut reader, 1, "working", "s1", json!({})).await?;
    assert_eq!(
        error_code(&reply),
        2003,
        "extension role is denied: {reply}"
    );

    // A second connection without a handshake is denied the gated method too.
    let mut fresh = connect(&sock).await?;
    let reply = report(&mut fresh, 1, "working", "s1", json!({})).await?;
    assert_eq!(error_code(&reply), 2002, "handshake missing comes first");
    Ok(())
}

/// REQ-022 via M54 T1 — invalid reports are rejected with `E3004` before any
/// side effect: no session, no tab, no notification.
#[tokio::test]
async fn invalid_reports_are_rejected_without_side_effects() -> anyhow::Result<()> {
    let h = harness("invalid").await?;
    let sock = spawn_server("invalid-sock", h.registry.clone())?;
    let mut reader = connect(&sock).await?;
    open_session(&mut reader, "cli").await?;

    for (label, params) in [
        (
            "unknown state",
            json!({ "state": "dancing", "agent": "a", "session_id": "s" }),
        ),
        (
            "empty session id",
            json!({ "state": "working", "agent": "a", "session_id": "" }),
        ),
        (
            "oversized title",
            json!({
                "state": "working", "agent": "a", "session_id": "s",
                "title": "x".repeat(500),
            }),
        ),
        (
            "inverted progress",
            json!({
                "state": "working", "agent": "a", "session_id": "s",
                "progress": { "done": 9, "total": 3 },
            }),
        ),
    ] {
        let reply = rpc(&mut reader, "asp.report", params, 7).await?;
        assert_eq!(
            error_code(&reply),
            3004,
            "{label} is a params violation: {reply}"
        );
    }
    let tabs = dashboard_tabs(&mut reader, 8).await?;
    assert!(
        tabs.iter()
            .all(|tab| tab.get("browser").and_then(Value::as_str) != Some("a")),
        "no session was created from invalid reports"
    );
    Ok(())
}
