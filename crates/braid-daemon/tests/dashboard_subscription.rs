//! M8 tests — subscription API with snapshot and delta streaming
//! (`docs/milestones/M8.md`).
//!
//! Milestone acceptance criteria pinned here (quoted from the plan):
//! - **M8 A2** — "A client that lags receives a resync snapshot, never a
//!   corrupted state." (see `subscription_queue` unit tests: drop-oldest ⇒
//!   the next event is a full snapshot flagged `recovery`, per REQ-032.)
//! - **M8 T1** — "Add `dashboard.subscribe` with `seq` numbers, … custom
//!   keyed patches per project/tab, coalescing window (≥ 50 ms), and
//!   resync-on-gap semantics." (see the seq/patch/coalescing tests.)
//! - **M8 T4** — "Measure payload sizes; target < 2 KB per typical delta."
//!   (see `typical_delta_stays_under_two_kilobytes`.)
//!
//! REQ-030/REQ-036/REQ-037/REQ-038 from `docs/protocol/v2.md` §10 are the
//! protocol-level oracle for the subscription lifecycle.

use braid_daemon::{Daemon, subscription};
use braid_model::{AgentStatus, BraidConfig, ProjectWorkspace, TabContextPayload};
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m8-sub-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Repo name the fixtures match against (the scanner needs a real `.git`).
const REPO: &str = "alpharepo";

async fn state_with(tag: &str) -> anyhow::Result<(braid_daemon::RegistryHandle, PathBuf)> {
    let dir = temp_dir(tag)?;
    let (tx, _) = broadcast::channel(16);
    let mut cfg = BraidConfig::default();
    cfg.repos.root_dir = dir.to_string_lossy().into_owned();
    Ok((
        Daemon::start(cfg, tx, FakePlatform::new().handles())
            .await?
            .registry,
        dir,
    ))
}

fn spawn_server(tag: &str, registry: braid_daemon::RegistryHandle) -> anyhow::Result<PathBuf> {
    // Distinct namespace from the state fixture dir: spawning the server
    // must not wipe the repositories root the test just created.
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
    if n == 0 {
        anyhow::bail!("connection closed");
    }
    Ok(serde_json::from_str(line.trim())?)
}

async fn handshake(reader: &mut BufReader<UnixStream>) -> anyhow::Result<()> {
    // M9 T3: `dashboard.subscribe` needs the Subscribe capability, which the
    // extension role no longer holds ("extension: tab.sync, tab.focus.ack");
    // these M8 mechanics tests use the full `raycast` role.

    send_json(
        reader,
        &json!({
            "v": 2, "id": "h", "kind": "request", "method": "session.open",
            "params": {"role": "raycast", "accept": ["v2"]}
        }),
    )
    .await?;
    let reply = read_json(reader).await?;
    assert_eq!(reply["kind"], "response");
    Ok(())
}

fn request(id: &str, method: &str, params: &Value) -> Value {
    json!({"v": 2, "id": id, "kind": "request", "method": method, "params": params})
}

fn tab(browser: &str, window: i64, tab_id: i64, title: &str) -> TabContextPayload {
    TabContextPayload {
        browser: browser.into(),
        window_id: window,
        tab_id,
        opener_tab_id: None,
        incognito: false,
        url: format!("https://chat.z.ai/{REPO}/turn"),
        title: format!("{REPO} — {title}"),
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

/// REQ-037: `dashboard.subscribe {include_snapshot:true}` returns the
/// subscription id plus the inline snapshot.
#[tokio::test]
async fn subscribe_with_snapshot_returns_id_and_projects() -> anyhow::Result<()> {
    let (state, _dir) = state_with("snap").await?;
    let sock = spawn_server("snap", state)?;
    let mut reader = connect(&sock).await?;
    handshake(&mut reader).await?;

    send_json(
        &mut reader,
        &request(
            "s1",
            "dashboard.subscribe",
            &json!({"include_snapshot": true}),
        ),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    assert_eq!(reply["kind"], "response", "got {reply}");
    let result = &reply["result"];
    assert!(
        result["subscription_id"].is_string(),
        "REQ-037: subscription_id: {result}"
    );
    assert!(
        result["snapshot"]["projects"].is_array(),
        "REQ-037: inline snapshot: {result}"
    );
    Ok(())
}

/// REQ-030/REQ-038: unsubscribing stops the events; unknown and repeated
/// unsubscribe calls succeed (idempotent).
#[tokio::test]
async fn unsubscribe_is_idempotent_and_stops_events() -> anyhow::Result<()> {
    let (state, _dir) = state_with("unsub").await?;
    let sock = spawn_server("unsub", state.clone())?;
    let mut reader = connect(&sock).await?;
    handshake(&mut reader).await?;

    send_json(
        &mut reader,
        &request("s1", "dashboard.subscribe", &json!({})),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    let sub_id = reply["result"]["subscription_id"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("subscription id missing: {reply}"))?
        .to_string();

    // REQ-038: events stop after unsubscribe.
    send_json(
        &mut reader,
        &request(
            "u1",
            "dashboard.unsubscribe",
            &json!({"subscription_id": sub_id}),
        ),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    assert_eq!(reply["result"], Value::Null, "unsubscribe result: {reply}");

    // REQ-030: unsubscribing again (and an unknown id) succeeds idempotently.
    send_json(
        &mut reader,
        &request(
            "u2",
            "dashboard.unsubscribe",
            &json!({"subscription_id": sub_id}),
        ),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    assert_eq!(reply["kind"], "response", "repeat unsubscribe: {reply}");
    assert_eq!(reply["result"], Value::Null);
    send_json(
        &mut reader,
        &request(
            "u3",
            "dashboard.unsubscribe",
            &json!({"subscription_id": "d-none"}),
        ),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    assert_eq!(reply["kind"], "response", "unknown unsubscribe: {reply}");

    // The connection stays usable afterwards.
    send_json(&mut reader, &request("p1", "dashboard.get", &json!({}))).await?;
    let reply = read_json(&mut reader).await?;
    assert_eq!(reply["kind"], "response");
    Ok(())
}

/// M8 T1: deltas carry monotonically increasing `seq` numbers and keyed
/// per-project patches; an unchanged resync produces no duplicate event
/// (INV-04 signature dedup).
#[tokio::test]
async fn deltas_carry_seq_and_project_keyed_patches() -> anyhow::Result<()> {
    let (state, repo_root) = state_with("seq").await?;
    // A real discovered repository so the dashboard can change.
    let repo_dir = repo_root.join(REPO);
    std::fs::create_dir_all(&repo_dir)?;
    gix::init(&repo_dir)?;
    let sock = spawn_server("seq", state.clone())?;
    let mut reader = connect(&sock).await?;
    handshake(&mut reader).await?;

    send_json(
        &mut reader,
        &request("s1", "dashboard.subscribe", &json!({})),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    assert!(reply["result"]["subscription_id"].is_string());

    // Mutation: a new tab syncs in → the project appears.
    let sync_tab = tab("brave", 1, 5, "first title");
    send_json(
        &mut reader,
        &request(
            "t1",
            "tab.sync",
            &json!({"browser": "brave", "tabs": [sync_tab]}),
        ),
    )
    .await?;
    let _ack = read_json(&mut reader).await?;

    let event = tokio::time::timeout(std::time::Duration::from_secs(3), read_json(&mut reader))
        .await
        .map_err(|e| anyhow::anyhow!("expected dashboard.updated: {e}"))??;
    assert_eq!(event["kind"], "event", "got {event}");
    assert_eq!(event["event"], "dashboard.updated", "got {event}");
    let data = &event["data"];
    assert_eq!(data["seq"], 1, "first delta seq: {event}");
    let patches = data["patches"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("patches array: {event}"))?;
    assert!(!patches.is_empty(), "M8 T1: keyed patches: {event}");
    let patch = &patches[0];
    assert_eq!(patch["op"], "upsert", "got {event}");
    assert!(
        patch["repo_name"].is_string() && patch["project"].is_object(),
        "M8 T1: project-keyed patch payload: {event}"
    );

    // INV-04: resyncing the identical tab produces no further event. The
    // first identical resync may emit one stabilization patch (the first
    // assembly records the repo-activity recency reason); from then on the
    // dashboard is byte-stable and a repeat resync stays quiet.
    send_json(
        &mut reader,
        &request(
            "t2",
            "tab.sync",
            &json!({"browser": "brave", "tabs": [sync_tab]}),
        ),
    )
    .await?;
    let _ack = read_json(&mut reader).await?;
    let mut seq = event["data"]["seq"].as_u64().unwrap_or(1);
    let mut quiet_ms = if host_load_is_high() { 2_500 } else { 700 };
    let stabilization = tokio::time::timeout(
        std::time::Duration::from_millis(quiet_ms),
        read_json(&mut reader),
    )
    .await;
    if let Ok(Ok(stabilized)) = stabilization {
        seq = stabilized["data"]["seq"].as_u64().unwrap_or(seq);
    }
    send_json(
        &mut reader,
        &request(
            "t2b",
            "tab.sync",
            &json!({"browser": "brave", "tabs": [sync_tab]}),
        ),
    )
    .await?;
    let _ack = read_json(&mut reader).await?;
    quiet_ms = if host_load_is_high() { 2_500 } else { 700 };
    let quiet = tokio::time::timeout(
        std::time::Duration::from_millis(quiet_ms),
        read_json(&mut reader),
    )
    .await;
    assert!(
        quiet.is_err(),
        "INV-04: unchanged dashboard must not re-emit: {quiet:?}"
    );

    // A real change emits the next seq.
    let changed = tab("brave", 1, 5, "second title");
    send_json(
        &mut reader,
        &request(
            "t3",
            "tab.sync",
            &json!({"browser": "brave", "tabs": [changed]}),
        ),
    )
    .await?;
    let _ack = read_json(&mut reader).await?;
    let event = tokio::time::timeout(std::time::Duration::from_secs(3), read_json(&mut reader))
        .await
        .map_err(|e| anyhow::anyhow!("expected second delta: {e}"))??;
    assert_eq!(
        event["data"]["seq"].as_u64(),
        Some(seq + 1),
        "seq increments: {event}"
    );
    assert!(
        event["ts"].is_u64(),
        "REQ-009: events carry epoch-ms ts: {event}"
    );
    Ok(())
}

/// M8 T1: bursts inside the coalescing window collapse into one event.
#[tokio::test]
async fn rapid_mutations_coalesce_into_few_events() -> anyhow::Result<()> {
    let (state, repo_root) = state_with("coalesce").await?;
    let repo_dir = repo_root.join(REPO);
    std::fs::create_dir_all(&repo_dir)?;
    gix::init(&repo_dir)?;
    let sock = spawn_server("coalesce", state.clone())?;
    let mut reader = connect(&sock).await?;
    handshake(&mut reader).await?;

    send_json(
        &mut reader,
        &request("s1", "dashboard.subscribe", &json!({})),
    )
    .await?;
    let _reply = read_json(&mut reader).await?;

    // Five mutations inside one coalescing window.
    for i in 0..5i64 {
        let t = tab("brave", 1, 10 + i, &format!("burst {i}"));
        send_json(
            &mut reader,
            &request(
                &format!("b{i}"),
                "tab.sync",
                &json!({"browser": "brave", "tabs": [t]}),
            ),
        )
        .await?;
        let _ack = read_json(&mut reader).await?;
    }

    // At most two events for the burst (coalescing ≥ 50 ms), at least one.
    let mut events = 0usize;
    for _ in 0..3 {
        match tokio::time::timeout(
            std::time::Duration::from_millis(900),
            read_json(&mut reader),
        )
        .await
        {
            Ok(env) => {
                let env = env?;
                if env["event"] == "dashboard.updated" {
                    events += 1;
                }
            }
            Err(_) => break,
        }
    }
    assert!(
        (1..=2).contains(&events),
        "M8 T1: burst must coalesce, got {events} events"
    );
    Ok(())
}

/// M8 T4: a typical single-project delta serializes under 2 KB.
#[tokio::test]
async fn typical_delta_stays_under_two_kilobytes() -> anyhow::Result<()> {
    let project = ProjectWorkspace {
        repo_name: "context-braid".into(),
        repo_path: "/Users/dev/Repos/context-braid".into(),
        git_branch: "feat/protocol-v2".into(),
        dirty_files: 3,
        favorite_editor: "zed".into(),
        last_commit_sha: "a5e9dd3a5e9dd3a5e9dd3a5e9dd3a5e9dd3a".into(),
        last_commit_msg: "feat: protocol v2 envelope router".into(),
        last_commit_ts: 1_764_846_400,
        commit_sparkline: vec![2, 5, 1, 8, 3],
        sparkline_png_path: String::new(),
        sparkline_png_path_dark: String::new(),
        repo_url: "https://github.com/elcoosp/context-braid".into(),
        recent_prs: Vec::new(),
        main_ci_status: String::new(),
        tabs: vec![
            tab("brave", 1, 5, "agent turn complete"),
            tab("chrome", 2, 9, "review the patch"),
        ],
        has_alert: true,
        muted_until_ms: 0,
        worktree_of: None,
        worktree_branch: None,
        branch_ci: None,
        pull_request: None,
        receipts_stale: false,
        forge_capabilities: None,
        child_repos: Vec::new(),
        forge_freshness: Vec::new(),
        match_details: Vec::new(),
        project: None,
        issue_links: Vec::new(),
        sub_projects: Vec::new(),
    };
    let old = vec![project.clone()];
    let mut changed = project.clone();
    changed.dirty_files = 4;
    changed.tabs[0].title = "agent turn complete — new title".into();
    let new = vec![changed];

    let delta = subscription::diff_dashboards(&old, &new);
    let event = subscription::delta_event_data(7, false, &delta);
    let bytes = serde_json::to_string(&event)?;
    assert!(
        bytes.len() < 2_048,
        "M8 T4: typical delta must stay < 2 KB, got {} bytes",
        bytes.len()
    );
    Ok(())
}

/// M8 A2 + REQ-032: the per-subscription queue drops the oldest event under
/// back-pressure and flags the next emission as a recovery resync (full
/// snapshot), so a lagging client never renders corrupted state.
#[test]
fn subscription_queue_recovers_with_full_snapshot_after_overflow() {
    let mut queue = subscription::SubscriptionQueue::new(2);
    let mk = |tag: &str| serde_json::to_string(&json!({ "event": tag })).unwrap_or_default();
    queue.push(mk("one"));
    queue.push(mk("two"));
    // Third push overflows: the oldest payload is dropped (drop-oldest).
    queue.push(mk("three"));
    assert!(
        queue.needs_recovery(),
        "M8 A2: overflow must arm the resync flag"
    );
    let drained = queue.drain();
    assert_eq!(drained.len(), 2, "queue keeps its newest events");
    // The flag is consumed by the next emission, which the subscriber loop
    // then upgrades to a full snapshot (REQ-032 data.recovery).
    assert!(queue.take_recovery(), "recovery flag consumed once");
    assert!(!queue.needs_recovery());
}

/// Project-keyed diff (M8 T1): add, remove and in-place change are detected;
/// unchanged projects are not re-emitted.
#[test]
fn diff_dashboards_emits_only_real_changes() {
    let base = ProjectWorkspace {
        repo_name: "alpha".into(),
        repo_path: "/tmp/alpha".into(),
        git_branch: "main".into(),
        dirty_files: 0,
        favorite_editor: "zed".into(),
        last_commit_sha: String::new(),
        last_commit_msg: String::new(),
        last_commit_ts: 0,
        commit_sparkline: vec![1],
        sparkline_png_path: String::new(),
        sparkline_png_path_dark: String::new(),
        repo_url: String::new(),
        recent_prs: Vec::new(),
        main_ci_status: String::new(),
        tabs: Vec::new(),
        has_alert: false,
        muted_until_ms: 0,
        worktree_of: None,
        worktree_branch: None,
        branch_ci: None,
        pull_request: None,
        receipts_stale: false,
        forge_capabilities: None,
        child_repos: Vec::new(),
        forge_freshness: Vec::new(),
        match_details: Vec::new(),
        project: None,
        issue_links: Vec::new(),
        sub_projects: Vec::new(),
    };
    let mut beta = base.clone();
    beta.repo_name = "beta".into();
    let old = vec![base.clone(), beta];

    // No change ⇒ no patches.
    assert!(subscription::diff_dashboards(&old, &old).is_empty());

    // alpha dirty_files bump ⇒ one upsert; beta removed ⇒ one remove.
    let mut alpha_changed = base.clone();
    alpha_changed.dirty_files = 2;
    let new = vec![alpha_changed];
    let patches = subscription::diff_dashboards(&old, &new);
    assert_eq!(patches.len(), 2, "one upsert + one remove: {patches:?}");
    assert!(
        patches
            .iter()
            .any(|p| p.op == braid_proto::v2::DashboardPatchOp::Upsert && p.repo_name == "alpha")
    );
    assert!(
        patches
            .iter()
            .any(|p| p.op == braid_proto::v2::DashboardPatchOp::Remove && p.repo_name == "beta")
    );
}

/// CREW rule: wall-clock timing gates skip when the shared host is loaded
/// (1-minute load average above 8) — the ratio-free absolute samples are
/// only meaningful on an idle machine.
fn host_load_is_high() -> bool {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("sysctl")
            .args(["-n", "vm.loadavg"])
            .output()
            .ok()
            .and_then(|out| {
                let text = String::from_utf8_lossy(&out.stdout).into_owned();
                text.split_whitespace()
                    .find_map(|token| token.parse::<f64>().ok())
            })
            .is_some_and(|load| load > 8.0)
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::fs::read_to_string("/proc/loadavg")
            .ok()
            .and_then(|raw| {
                raw.split_whitespace()
                    .next()
                    .and_then(|value| value.parse::<f64>().ok())
            })
            .is_some_and(|load| load > 8.0)
    }
}
