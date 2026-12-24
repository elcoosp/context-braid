//! M116 tests — the attention inbox through the real protocol seams
//! (`docs/milestones/M116.md`).
//!
//! Plan acceptance criteria pinned here (quoted from the plan):
//! - **M116 A1** — "Handled items disappear and stay gone across restarts;
//!   snoozed items return on time."
//! - **M116 A2** — "Jump-to-next-alert follows the same order the inbox
//!   displays."
//! - **M116 T1** — "Define
//!   `AttentionItem{session, reason, since, state(new|seen|snoozed|resolved)}`
//!   persisted and driven by events; auto-resolve on user focus/completion."
//! - **M116 T2** — "UI: inbox list in the app/Raycast, keyboard triage
//!   (J/K, E to ack, S to snooze), count badges." (the daemon surfaces the
//!   list + actions + counts the UIs consume; the UIs are covered by the
//!   Raycast vitest suite and the Swift client changes)
//! - **M116 T3** — "Jump-next-alert uses inbox ordering rather than
//!   scanning tabs."
//!
//! The seams are the real ones: the v2 socket (the M115 rig pattern) for the
//! `inbox.*` methods and the `inbox.changed` push, the production delivery
//! tail for the raise events, and a file-backed [`braid_store::SqliteStore`]
//! the daemon restarts over — durability is the store's, not a test double's.

use braid_model::{AgentStatus, BraidConfig, TabContextPayload};
use braid_platform::FakePlatform;
use braid_store::BraidStore as _;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

/// 2026-12-13T10:30:00Z (the `notify_policy` harness epoch).
const T0: u64 = 1_797_157_800_000;

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m116-inbox-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

struct Rig {
    fake: FakePlatform,
    sock: PathBuf,
    registry: braid_daemon::RegistryHandle,
    _daemon: braid_daemon::Daemon,
}

/// Boots a daemon over a real Unix socket with the production delivery tail
/// and the durable store wired in `Daemon::start_with_store` (not a test
/// double). No git fixture is needed — the inbox assertions read the
/// delivered payloads and the store rows, not the repo label.
async fn rig(tag: &str, db: &Path) -> anyhow::Result<Rig> {
    rig_in(tag, db, &temp_dir(&format!("{tag}-root"))?).await
}

/// Like [`rig`] but boots over an existing root — the jump test plants a
/// real git repository so the M66 discovery engine finds it and the
/// assembled dashboard carries the tabs (A2 needs a real target).
async fn rig_in(tag: &str, db: &Path, root: &Path) -> anyhow::Result<Rig> {
    let fake = FakePlatform::new();
    fake.clock.set_millis(T0);
    let (tx, _) = broadcast::channel(64);
    let mut cfg = BraidConfig::default();
    cfg.repos.root_dir = root.to_string_lossy().into_owned();
    let (store, notice) = braid_store::SqliteStore::open(db)?;
    assert!(
        matches!(notice, braid_store::RecoveryNotice::Clean),
        "the test database must open clean: {notice:?}"
    );
    let daemon =
        braid_daemon::Daemon::start_with_store(cfg, tx, fake.handles(), Arc::new(store)).await?;
    let registry = daemon.registry.clone();
    let serve_registry = daemon.registry.clone();
    let sock = temp_dir(&format!("{tag}-sock"))?.join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    tokio::spawn(async move {
        let _ = braid_daemon::server::serve(listener, serve_registry).await;
    });
    Ok(Rig {
        fake,
        sock,
        registry,
        _daemon: daemon,
    })
}

async fn connect(sock: &PathBuf) -> anyhow::Result<BufReader<UnixStream>> {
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

/// Reads until the next response envelope — the v2 socket interleaves pump
/// events (heartbeats, pushes) between replies, so a raw single-line read
/// would race them. Skipped events are buffered into `pending` so a later
/// `wait_event` observes them in order.
async fn read_response(
    reader: &mut BufReader<UnixStream>,
    pending: &mut Vec<Value>,
) -> anyhow::Result<Value> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        anyhow::ensure!(
            tokio::time::Instant::now() < deadline,
            "no response envelope arrived"
        );
        let mut line = String::new();
        let read =
            tokio::time::timeout(Duration::from_millis(500), reader.read_line(&mut line)).await;
        let Ok(Ok(count)) = read else { continue };
        if count == 0 {
            anyhow::bail!("connection closed while waiting for a response");
        }
        let value: Value = serde_json::from_str(line.trim())?;
        if value["kind"] == "response" || value["kind"] == "error" {
            return Ok(value);
        }
        pending.push(value);
    }
}

async fn handshake(
    reader: &mut BufReader<UnixStream>,
    pending: &mut Vec<Value>,
    role: &str,
) -> anyhow::Result<Value> {
    send_json(
        reader,
        &json!({
            "v": 2, "id": "h", "kind": "request", "method": "session.open",
            "params": {"role": role, "accept": ["v2"]}
        }),
    )
    .await?;
    read_response(reader, pending).await
}

fn request(id: &str, method: &str, params: &Value) -> Value {
    json!({"v": 2, "id": id, "kind": "request", "method": method, "params": params})
}

/// One tab payload for the sync bursts (the M115 rig shape).
fn tab(status: AgentStatus, now_ms: u64, tab_id: i64) -> TabContextPayload {
    TabContextPayload {
        browser: "chrome".into(),
        window_id: 301,
        tab_id,
        opener_tab_id: None,
        incognito: false,
        // The repo-name mention in the URL is the fixture's match signal:
        // title (0.50) + url (0.50) clears the M69 bind threshold (0.60),
        // so the assembled dashboard carries the tab and the jump has a
        // real target.
        url: "https://chat.example/demowidget/c/abc123".into(),
        title: "demowidget — agent".into(),
        context_snippet: "Working".into(),
        status,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: now_ms,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: Some(format!("conv-{tab_id}")),
        remote_host: None,
    }
}

/// One sync burst that reports `tabs` at `now_ms` (the reporter role).
async fn sync_tabs(
    rig: &Rig,
    reporter: &mut BufReader<UnixStream>,
    reporter_pending: &mut Vec<Value>,
    id: &str,
    tabs: &[TabContextPayload],
    now_ms: u64,
) -> anyhow::Result<()> {
    rig.fake.clock.set_millis(now_ms);
    let params = json!({
        "browser": "chrome",
        "profile_id": "default",
        "tabs": tabs,
    });
    send_json(reporter, &request(id, "tab.sync", &params)).await?;
    let reply = read_response(reporter, reporter_pending).await?;
    assert_eq!(reply["kind"], "response", "tab.sync must succeed: {reply}");
    Ok(())
}

/// Waits for the next event named `event` (the notify channel carries the
/// deliveries, the withdrawals and the inbox changes).
async fn wait_event(
    reader: &mut BufReader<UnixStream>,
    event: &str,
    pending: &mut Vec<Value>,
) -> anyhow::Result<Value> {
    if let Some(at) = pending.iter().position(|value| value["event"] == event) {
        return Ok(pending.remove(at));
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        anyhow::ensure!(
            tokio::time::Instant::now() < deadline,
            "no {event} event arrived"
        );
        let mut line = String::new();
        let read =
            tokio::time::timeout(Duration::from_millis(500), reader.read_line(&mut line)).await;
        let Ok(Ok(count)) = read else { continue };
        if count == 0 {
            anyhow::bail!("connection closed while waiting for {event}");
        }
        let value: Value = serde_json::from_str(line.trim())?;
        if value["event"] == event {
            return Ok(value);
        }
        pending.push(value);
    }
}

/// The app-role socket client (open + notify subscribe); returns the
/// negotiated `inbox_event` name the subscription advertises.
async fn app_client(
    rig: &Rig,
    pending: &mut Vec<Value>,
) -> anyhow::Result<(BufReader<UnixStream>, String)> {
    let mut app = connect(&rig.sock).await?;
    let open = handshake(&mut app, pending, "app").await?;
    assert_eq!(open["kind"], "response", "app handshake must succeed");
    send_json(&mut app, &request("n1", "notify.subscribe", &json!({}))).await?;
    let reply = read_response(&mut app, pending).await?;
    assert_eq!(reply["kind"], "response", "subscribe must succeed: {reply}");
    let inbox_event = reply["result"]["inbox_event"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    Ok((app, inbox_event))
}

/// Drives the burst rhythm that delivers one `NeedsAttention` banner (the
/// M115 rhythm: two working confirmations, then the attention status).
async fn deliver_attention_banner(
    rig: &Rig,
    reporter: &mut BufReader<UnixStream>,
    reporter_pending: &mut Vec<Value>,
    tab_id: i64,
    at: u64,
) -> anyhow::Result<()> {
    sync_tabs(
        rig,
        reporter,
        reporter_pending,
        "warm",
        &[tab(AgentStatus::Working, at, tab_id)],
        at,
    )
    .await?;
    sync_tabs(
        rig,
        reporter,
        reporter_pending,
        "warm-2",
        &[tab(AgentStatus::Working, at + 1_500, tab_id)],
        at + 1_500,
    )
    .await?;
    sync_tabs(
        rig,
        reporter,
        reporter_pending,
        "alert",
        &[tab(AgentStatus::NeedsAttention, at + 3_000, tab_id)],
        at + 3_000,
    )
    .await?;
    Ok(())
}

/// The legacy v1 jump line over its own connection (§8: the first line
/// decides the wire mode — a legacy client connects and sends
/// `jump_next_alert` as its first line, exactly what the app hotkey and
/// the Raycast command do).
async fn legacy_jump(sock: &Path) -> anyhow::Result<Value> {
    let mut conn = connect(&sock.to_path_buf()).await?;
    conn.get_mut()
        .write_all(br#"{"type": "jump_next_alert"}"#)
        .await?;
    conn.get_mut().write_all(b"\n").await?;
    conn.get_mut().flush().await?;
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(5), conn.read_line(&mut line))
        .await
        .map_err(|_| anyhow::anyhow!("the jump reply timed out"))??;
    Ok(serde_json::from_str(line.trim())?)
}

/// `inbox.list` over the real socket; returns the result object.
async fn inbox_list(
    _rig: &Rig,
    reader: &mut BufReader<UnixStream>,
    pending: &mut Vec<Value>,
    id: &str,
) -> anyhow::Result<Value> {
    send_json(reader, &request(id, "inbox.list", &json!({}))).await?;
    let reply = read_response(reader, pending).await?;
    assert_eq!(
        reply["kind"], "response",
        "inbox.list must succeed: {reply}"
    );
    Ok(reply["result"].clone())
}

/// M116 T1: the delivered alert enters the inbox as a `new` item carrying
/// the plan's shape — `session`, `reason`, `since`, `state` — and the
/// `inbox.changed` push rides the subscribed app channel (T1: "persisted
/// and driven by events").
#[tokio::test]
async fn delivered_alerts_enter_the_inbox_and_push_changes() -> anyhow::Result<()> {
    let db = temp_dir("raise")?.join("braid.db");
    let rig = rig("raise", &db).await.unwrap();
    let mut app_pending: Vec<Value> = Vec::new();
    let (mut app, inbox_event) = app_client(&rig, &mut app_pending).await.unwrap();
    assert_eq!(
        inbox_event, "inbox.changed",
        "the subscription advertises the inbox event name (T1)"
    );
    let mut reporter = connect(&rig.sock).await.unwrap();
    let mut reporter_pending: Vec<Value> = Vec::new();
    handshake(&mut reporter, &mut reporter_pending, "extension")
        .await
        .unwrap();
    deliver_attention_banner(&rig, &mut reporter, &mut reporter_pending, 402, T0)
        .await
        .unwrap();

    let changed = wait_event(&mut app, "inbox.changed", &mut app_pending)
        .await
        .unwrap();
    assert_eq!(
        changed["data"]["counts"]["new"], 1,
        "the raise push carries the badge counts: {}",
        changed["data"]
    );

    let list = inbox_list(&rig, &mut app, &mut app_pending, "l1")
        .await
        .unwrap();
    let items = list["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "one attention item: {list}");
    let item = &items[0];
    assert_eq!(item["state"], "new", "a fresh raise is new: {item}");
    assert_eq!(item["reason"], "needs_attention", "the kind is the reason");
    assert!(
        item["session"].as_str().is_some_and(|s| !s.is_empty()),
        "the session rides the item (T1 shape): {item}"
    );
    assert_eq!(item["tab_id"], 402, "the tab identity rides for the jump");
    assert_eq!(list["counts"]["new"], 1, "the badge count rides the list");
    assert!(
        item["id"].as_str().is_some_and(|s| !s.is_empty()),
        "the stable id (the delivered alert's dedup id) rides: {item}"
    );

    // The item is durable: the store row exists after a flush.
    rig.registry.flush_store().await.unwrap();
    let (store, _) = braid_store::SqliteStore::open(&db).unwrap();
    let rows = store.recent_attention_items(16).unwrap();
    assert_eq!(rows.len(), 1, "the item persisted to the store: {rows:?}");
    assert_eq!(rows[0].state, "new", "the persisted state");
    Ok(())
}

/// M116 T1/A1: the focus auto-resolve — focusing the tab the alert came
/// from resolves the item without an explicit ack (T1: "auto-resolve on
/// user focus/completion"), and a new turn raises a fresh item.
#[tokio::test]
async fn focusing_the_tab_auto_resolves_its_items() -> anyhow::Result<()> {
    let db = temp_dir("focus")?.join("braid.db");
    let rig = rig("focus", &db).await.unwrap();
    let mut app_pending: Vec<Value> = Vec::new();
    let (mut app, _) = app_client(&rig, &mut app_pending).await.unwrap();
    let mut reporter = connect(&rig.sock).await.unwrap();
    let mut reporter_pending: Vec<Value> = Vec::new();
    handshake(&mut reporter, &mut reporter_pending, "extension")
        .await
        .unwrap();
    deliver_attention_banner(&rig, &mut reporter, &mut reporter_pending, 402, T0)
        .await
        .unwrap();
    let list = inbox_list(&rig, &mut app, &mut app_pending, "l1")
        .await
        .unwrap();
    assert_eq!(list["items"].as_array().expect("items").len(), 1);

    // The user focuses the tab: the item auto-resolves.
    rig.fake.clock.set_millis(T0 + 4_000);
    send_json(
        &mut reporter,
        &request(
            "f1",
            "tab.notify_focused",
            &json!({"browser": "chrome", "profile_id": "default", "window_id": 301, "tab_id": 402}),
        ),
    )
    .await
    .unwrap();
    let focus_reply = read_response(&mut reporter, &mut reporter_pending)
        .await
        .unwrap();
    assert_eq!(
        focus_reply["kind"], "response",
        "tab.notify_focused must succeed: {focus_reply}"
    );
    let list = inbox_list(&rig, &mut app, &mut app_pending, "l2")
        .await
        .unwrap();
    assert!(
        list["items"].as_array().expect("items").is_empty(),
        "the focus resolved the item (T1 auto-resolve): {list}"
    );
    assert_eq!(list["counts"]["new"], 0, "the badge count followed");

    // A new turn raises a fresh item — the queue is not dead after a resolve.
    deliver_attention_banner(&rig, &mut reporter, &mut reporter_pending, 402, T0 + 10_000)
        .await
        .unwrap();
    let list = inbox_list(&rig, &mut app, &mut app_pending, "l3")
        .await
        .unwrap();
    let items = list["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "the new turn raises a fresh item: {list}");
    assert_eq!(items[0]["state"], "new");
    Ok(())
}

/// M116 A1 (first half): handled items disappear and STAY GONE across
/// restarts — the ack is the durable resolved state, and a restart over the
/// same store never resurrects it.
#[tokio::test]
async fn acked_items_stay_gone_across_restarts() -> anyhow::Result<()> {
    let db = temp_dir("ack-restart")?.join("braid.db");
    let first = rig("ack-restart", &db).await.unwrap();
    let mut reporter = connect(&first.sock).await.unwrap();
    let mut reporter_pending: Vec<Value> = Vec::new();
    handshake(&mut reporter, &mut reporter_pending, "extension")
        .await
        .unwrap();
    deliver_attention_banner(&first, &mut reporter, &mut reporter_pending, 402, T0)
        .await
        .unwrap();

    let mut app_pending: Vec<Value> = Vec::new();
    let (mut app, _) = app_client(&first, &mut app_pending).await.unwrap();
    let list = inbox_list(&first, &mut app, &mut app_pending, "l1")
        .await
        .unwrap();
    let items = list["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "the item waits: {list}");
    let id = items[0]["id"].as_str().expect("id").to_string();

    // E-to-ack: the handled item leaves the queue.
    send_json(&mut app, &request("a1", "inbox.ack", &json!({"id": id})))
        .await
        .unwrap();
    let ack_reply = read_response(&mut app, &mut app_pending).await.unwrap();
    assert_eq!(ack_reply["kind"], "response", "inbox.ack must succeed");
    assert_eq!(
        ack_reply["result"]["resolved"], true,
        "the ack resolved the item: {ack_reply}"
    );
    let list = inbox_list(&first, &mut app, &mut app_pending, "l2")
        .await
        .unwrap();
    assert!(
        list["items"].as_array().expect("items").is_empty(),
        "the handled item disappeared: {list}"
    );
    first.registry.flush_store().await.unwrap();

    // The restart: a fresh daemon over the same database file. The handled
    // item stays gone (A1) — resolved state is durable, not a memory trick.
    drop(first);
    let rig2 = rig("ack-restart-2", &db).await.unwrap();
    let mut restart_pending: Vec<Value> = Vec::new();
    let (mut app2, _) = app_client(&rig2, &mut restart_pending).await.unwrap();
    let list = inbox_list(&rig2, &mut app2, &mut restart_pending, "l1")
        .await
        .unwrap();
    assert!(
        list["items"].as_array().expect("items").is_empty(),
        "A1: the handled item stays gone across restarts: {list}"
    );
    Ok(())
}

/// M116 A1 (second half): snoozed items return on time — the S action
/// parks the item until the preset's bound and the maintenance sweep
/// (the sync burst's prune pass, no new timers, INV-01) returns it to
/// `new` exactly past the bound.
#[tokio::test]
async fn snoozed_items_return_on_time() -> anyhow::Result<()> {
    let db = temp_dir("snooze")?.join("braid.db");
    let rig = rig("snooze", &db).await.unwrap();
    let mut reporter = connect(&rig.sock).await.unwrap();
    let mut reporter_pending: Vec<Value> = Vec::new();
    handshake(&mut reporter, &mut reporter_pending, "extension")
        .await
        .unwrap();
    deliver_attention_banner(&rig, &mut reporter, &mut reporter_pending, 402, T0)
        .await
        .unwrap();

    let mut app_pending: Vec<Value> = Vec::new();
    let (mut app, _) = app_client(&rig, &mut app_pending).await.unwrap();
    let list = inbox_list(&rig, &mut app, &mut app_pending, "l1")
        .await
        .unwrap();
    let items = list["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "the item waits: {list}");
    let id = items[0]["id"].as_str().expect("id").to_string();

    // S-to-snooze with the M113 ten-minute preset.
    send_json(
        &mut app,
        &request(
            "s1",
            "inbox.snooze",
            &json!({"id": id, "preset": "ten_minutes"}),
        ),
    )
    .await
    .unwrap();
    let snooze_reply = read_response(&mut app, &mut app_pending).await.unwrap();
    assert_eq!(
        snooze_reply["kind"], "response",
        "inbox.snooze must succeed"
    );
    let until = snooze_reply["result"]["snoozed_until_ms"]
        .as_u64()
        .expect("the bound rides the reply");
    assert_eq!(
        until,
        T0 + 3_000 + 600_000,
        "the ten-minute preset resolves to now + 10 min (the clock sits at the burst)"
    );
    let list = inbox_list(&rig, &mut app, &mut app_pending, "l2")
        .await
        .unwrap();
    let items = list["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "the snoozed item still lists (parked)");
    assert_eq!(items[0]["state"], "snoozed", "the parked state: {items:?}");
    assert_eq!(
        items[0]["snooze_until_ms"], until,
        "the return bound rides the item"
    );
    assert_eq!(list["counts"]["snoozed"], 1, "the badge count split");

    // Before the bound the item stays parked across bursts...
    sync_tabs(
        &rig,
        &mut reporter,
        &mut reporter_pending,
        "idle",
        &[tab(AgentStatus::NeedsAttention, T0 + 10_000, 402)],
        T0 + 10_000,
    )
    .await
    .unwrap();
    let list = inbox_list(&rig, &mut app, &mut app_pending, "l3")
        .await
        .unwrap();
    let items = list["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "still parked before the bound");
    assert_eq!(items[0]["state"], "snoozed");

    // ...and returns exactly past it (A1: "snoozed items return on time").
    sync_tabs(
        &rig,
        &mut reporter,
        &mut reporter_pending,
        "late",
        &[tab(AgentStatus::NeedsAttention, T0 + 610_000, 402)],
        T0 + 610_000,
    )
    .await
    .unwrap();
    let list = inbox_list(&rig, &mut app, &mut app_pending, "l4")
        .await
        .unwrap();
    let items = list["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "the item returned: {list}");
    assert_eq!(items[0]["state"], "new", "the snooze expired back to new");
    Ok(())
}

/// M116 A2/T3: jump-to-next-alert follows the same order the inbox
/// displays — the inbox ordering decides the target (T3: "Jump-next-alert
/// uses inbox ordering rather than scanning tabs"), each jump marks the
/// presented item `seen`, and the next jump moves to the next item in the
/// same order.
#[tokio::test]
async fn jump_follows_the_inbox_order() -> anyhow::Result<()> {
    let db = temp_dir("jump")?.join("braid.db");
    let root = temp_dir("jump-root")?;
    let repo = root.join("demowidget");
    std::fs::create_dir_all(&repo)?;
    let cmds: &[&[&str]] = &[
        &["git", "init", "-q", "-b", "main"],
        &[
            "git",
            "-c",
            "user.email=t@example",
            "-c",
            "user.name=t",
            "commit",
            "--allow-empty",
            "-q",
            "-m",
            "init",
        ],
    ];
    for args in cmds {
        let ok = std::process::Command::new(args[0])
            .args(&args[1..])
            .current_dir(&repo)
            .status()
            .map_err(|err| anyhow::anyhow!("git failed: {err}"))?;
        assert!(ok.success(), "git {args:?} failed");
    }
    let rig = rig_in("jump", &db, &root).await.unwrap();
    let mut app_pending: Vec<Value> = Vec::new();
    let (mut app, _) = app_client(&rig, &mut app_pending).await.unwrap();
    let mut reporter = connect(&rig.sock).await.unwrap();
    let mut reporter_pending: Vec<Value> = Vec::new();
    handshake(&mut reporter, &mut reporter_pending, "extension")
        .await
        .unwrap();

    // Two alerting turns at distinct times: the inbox order is oldest-first,
    // tab 402 raised before tab 503.
    deliver_attention_banner(&rig, &mut reporter, &mut reporter_pending, 402, T0)
        .await
        .unwrap();
    deliver_attention_banner(&rig, &mut reporter, &mut reporter_pending, 503, T0 + 10_000)
        .await
        .unwrap();
    let list = inbox_list(&rig, &mut app, &mut app_pending, "l1")
        .await
        .unwrap();
    let items = list["items"].as_array().expect("items");
    assert_eq!(items.len(), 2, "both raises wait: {list}");
    let first_id = items[0]["id"].as_str().expect("id").to_string();
    let second_id = items[1]["id"].as_str().expect("id").to_string();
    let first_tab = items[0]["tab_id"].as_i64().expect("tab id");
    assert_eq!(
        (first_tab, items[1]["tab_id"].as_i64().expect("tab id 2")),
        (402, 503),
        "the display order is oldest-first: {items:?}"
    );

    // The legacy jump line (the app hotkey path): targets the inbox's first
    // item, not a tab scan.
    // The extension's snapshot carries the whole browser's tabs — re-report
    // both alerting tabs so the assembled dashboard carries both targets
    // (the replayed turns stay deduped: no new banners, no new items).
    sync_tabs(
        &rig,
        &mut reporter,
        &mut reporter_pending,
        "both",
        &[
            tab(AgentStatus::NeedsAttention, T0 + 14_000, 402),
            tab(AgentStatus::NeedsAttention, T0 + 14_000, 503),
        ],
        T0 + 14_000,
    )
    .await
    .unwrap();
    let jump_reply = legacy_jump(&rig.sock).await?;
    assert_eq!(jump_reply["type"], "ack", "the jump answers: {jump_reply}");
    let list = inbox_list(&rig, &mut app, &mut app_pending, "l2")
        .await
        .unwrap();
    let state_of = |list: &Value, id: &str| -> String {
        list["items"]
            .as_array()
            .expect("items")
            .iter()
            .find(|item| item["id"] == id)
            .and_then(|item| item["state"].as_str())
            .expect("the item stays listed")
            .to_string()
    };
    assert_eq!(
        state_of(&list, &first_id),
        "seen",
        "the jump presented the inbox's first item (A2)"
    );
    assert_eq!(
        state_of(&list, &second_id),
        "new",
        "the second item waits its turn"
    );
    // The display order followed the state ranks: the presented item moved
    // behind the still-new one (the shared ordering function decides both).

    // The second jump follows the same displayed order to the next item.
    let _ = legacy_jump(&rig.sock).await?;
    let list = inbox_list(&rig, &mut app, &mut app_pending, "l3")
        .await
        .unwrap();
    assert_eq!(
        state_of(&list, &first_id),
        "seen",
        "the first item stays presented"
    );
    assert_eq!(
        state_of(&list, &second_id),
        "seen",
        "the second jump walked the displayed order (A2)"
    );
    Ok(())
}
