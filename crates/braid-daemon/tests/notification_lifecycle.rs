//! M115 tests — the notification lifecycle through the real protocol seams
//! (`docs/milestones/M115.md`).
//!
//! Plan acceptance criteria pinned here (quoted from the plan):
//! - **M115 A1** — "Focusing a tab clears its delivered notifications
//!   within 500 ms."
//! - **M115 A2** — "Re-notifying the same turn never produces duplicates."
//! - **M115 T1** — "Stable identifiers per `(session, turn, kind)`;
//!   update-in-place; `removeDeliveredNotifications` on focus, resume,
//!   mute or session end."
//! - **M115 T2** — "Expiry for transient kinds; Notification Center
//!   summary grouping."
//! - **M115 T3** — "Tests with fake notifier verifying add/update/remove
//!   sequences."
//!
//! The seam is the real v2 socket (the `sound_pipeline` rig pattern): the
//! app role subscribes to the delivery channel, the extension reports
//! bursts, and the withdrawals ride the same authenticated channel as the
//! `notify.deliver` pushes — the JSON the app channel and the macOS helper
//! transport consume. The fake platform records the add/withdraw sequence
//! (T3) while the socket asserts the wire contract and the A1 latency.

use braid_model::{AgentStatus, BraidConfig, TabContextPayload};
use braid_platform::{FakePlatform, WithdrawalReason};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

/// 2026-12-13T10:30:00Z (the `notify_policy` harness epoch).
const T0: u64 = 1_797_157_800_000;

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir =
        std::env::temp_dir().join(format!("braid-m115-lifecycle-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

struct Rig {
    fake: FakePlatform,
    sock: PathBuf,
    registry: braid_daemon::RegistryHandle,
}

/// Boots a daemon over a real Unix socket with the production delivery tail
/// wired in `Daemon::start` (not a test double). No git fixture is needed —
/// the lifecycle assertions read the stamped payload and the withdrawal
/// pushes, not the repo label.
async fn rig(tag: &str) -> anyhow::Result<Rig> {
    rig_with(tag, |_| {}).await
}

/// Like [`rig`] but lets the test shape the config before boot (the M115
/// transient expiry rides the same `NotificationsConfig` the daemon runs).
async fn rig_with(tag: &str, shape: impl FnOnce(&mut BraidConfig)) -> anyhow::Result<Rig> {
    let dir = temp_dir(tag)?;
    let fake = FakePlatform::new();
    fake.clock.set_millis(T0);
    let (tx, _) = broadcast::channel(64);
    let mut cfg = BraidConfig::default();
    cfg.repos.root_dir = dir.to_string_lossy().into_owned();
    shape(&mut cfg);
    let daemon = braid_daemon::Daemon::start(cfg, tx, fake.handles()).await?;
    let registry = daemon.registry.clone();
    let sock = temp_dir(&format!("{tag}-sock"))?.join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    tokio::spawn(async move {
        let _ = braid_daemon::server::serve(listener, daemon.registry).await;
    });
    Ok(Rig {
        fake,
        sock,
        registry,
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

/// Reads until the next response envelope — the v2 socket interleaves
/// pump events (heartbeats, pushes) between replies, so a raw single-line
/// read would race them. Skipped events are buffered into `pending` so a
/// later `wait_event` observes them in order (the withdrawal push may land
/// on the socket before the reply of the request that triggered it).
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

/// One tab payload for the sync bursts (the `sound_pipeline` shape); each
/// tab carries its own conversation so a session archive withdraws exactly
/// one session's banners.
fn tab(status: AgentStatus, now_ms: u64, tab_id: i64) -> TabContextPayload {
    TabContextPayload {
        browser: "chrome".into(),
        window_id: 301,
        tab_id,
        opener_tab_id: None,
        incognito: false,
        url: "https://chat.example/c/abc123".into(),
        title: "demo — agent".into(),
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

/// Waits for the next event named `event` (the notify channel carries both
/// the M111 deliveries and the M115 withdrawals). The events a previous
/// `read_response` buffered are consulted first, in order.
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
/// negotiated `withdraw_event` name the subscription advertises.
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
    let withdraw_event = reply["result"]["withdraw_event"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    Ok((app, withdraw_event))
}

/// Drives the burst rhythm that delivers one NeedsAttention banner: the
/// warm-up sight, the working confirmation, then the attention status (the
/// `sound_pipeline` rhythm — no task hints, so the kind rides the status
/// machine).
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

/// The identifier grammar `session|<session id>|<turn>|<kind>` — the
/// session id itself carries `|` (M72), so the tail segments peel from the
/// end.
fn session_id_of(identifier: &str) -> String {
    identifier
        .strip_prefix("session|")
        .expect("the session-scoped id grammar")
        .rsplit('|')
        .skip(2)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("|")
}

/// M115 T1/A1: the delivered banner carries the stable
/// `(session, turn, kind)` identifier, and focusing the tab withdraws it —
/// the `notify.withdraw` push rides the same authenticated app channel and
/// lands within the 500 ms budget (A1), measured over the real socket.
#[tokio::test]
async fn focus_withdraws_the_delivered_banner_within_budget() {
    let rig = rig("focus").await.unwrap();
    let mut app_pending: Vec<Value> = Vec::new();
    let (mut app, withdraw_event) = app_client(&rig, &mut app_pending).await.unwrap();
    assert_eq!(
        withdraw_event, "notify.withdraw",
        "the subscription advertises the withdrawal event name (T1)"
    );
    let mut reporter = connect(&rig.sock).await.unwrap();
    let mut reporter_pending: Vec<Value> = Vec::new();
    handshake(&mut reporter, &mut reporter_pending, "extension")
        .await
        .unwrap();
    deliver_attention_banner(&rig, &mut reporter, &mut reporter_pending, 402, T0)
        .await
        .unwrap();

    let deliver = wait_event(&mut app, "notify.deliver", &mut app_pending)
        .await
        .unwrap();
    let identifier = deliver["data"]["identifier"]
        .as_str()
        .expect("the stable identifier is stamped")
        .to_string();
    assert!(
        identifier.starts_with("session|"),
        "the session-scoped identity grammar: {identifier}"
    );
    // The kind rides as its stable code (1 = needs_attention, the
    // decide_alerts mapping) and the turn as its epoch — the
    // `(session, turn, kind)` identity grammar (T1).
    assert!(
        identifier.ends_with("|1|1"),
        "the turn and kind keys close the identifier: {identifier}"
    );

    // A1: focus the tab and measure the withdrawal over the real socket.
    rig.fake.clock.set_millis(T0 + 4_000);
    let started = tokio::time::Instant::now();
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
    let withdraw = wait_event(&mut app, &withdraw_event, &mut app_pending)
        .await
        .unwrap();
    let elapsed = started.elapsed();
    assert_eq!(
        withdraw["data"]["reason"], "focus",
        "the withdrawal names its trigger: {}",
        withdraw["data"]
    );
    assert_eq!(
        withdraw["data"]["identifiers"],
        json!([identifier]),
        "the delivered identifier is withdrawn: {}",
        withdraw["data"]
    );
    assert!(
        elapsed < Duration::from_millis(500),
        "A1: focus clears within 500 ms, took {elapsed:?}"
    );

    // T3: the fake notifier recorded the add/withdraw sequence.
    let ops = rig.fake.notifier.lifecycle_ops();
    let withdrawn = ops
        .iter()
        .filter(|op| matches!(op, braid_platform::LifecycleOp::Withdrawn(_)))
        .count();
    assert_eq!(withdrawn, 1, "one withdrawal was recorded: {ops:?}");
    let recorded = rig
        .fake
        .notifier
        .withdrawn()
        .into_iter()
        .next()
        .expect("the withdrawal was recorded");
    assert_eq!(recorded.reason, WithdrawalReason::Focus);
    assert_eq!(recorded.identifiers, vec![identifier]);
}

/// M115 T1/A2: re-notifying the same turn never produces duplicates — the
/// dedup gate swallows the replay (INV-14), and the identifier the OS sees
/// stays `(session, turn, kind)`-stable, so a re-post would update the same
/// banner in place rather than stacking a new one. No app client is
/// subscribed here, so the deliveries fall back to the platform transport
/// (the M111 routing) and the fake records the exact add/update/remove
/// sequence (T3).
#[tokio::test]
async fn re_notifying_the_same_turn_never_duplicates() {
    let rig = rig("dedup").await.unwrap();
    let mut reporter = connect(&rig.sock).await.unwrap();
    let mut reporter_pending: Vec<Value> = Vec::new();
    handshake(&mut reporter, &mut reporter_pending, "extension")
        .await
        .unwrap();
    deliver_attention_banner(&rig, &mut reporter, &mut reporter_pending, 402, T0)
        .await
        .unwrap();
    let recorded = rig.fake.notifier.recorded();
    assert_eq!(recorded.len(), 1, "one banner was delivered");
    let identifier = recorded[0].identifier.clone();
    assert!(!identifier.is_empty(), "the stable identifier is stamped");

    // The same turn replays: the same status, a fresh burst id — the dedup
    // gate must hold (no second delivery, no duplicate banner).
    sync_tabs(
        &rig,
        &mut reporter,
        &mut reporter_pending,
        "replay",
        &[tab(AgentStatus::NeedsAttention, T0 + 3_500, 402)],
        T0 + 3_500,
    )
    .await
    .unwrap();
    let ops = rig.fake.notifier.lifecycle_ops();
    let delivered = ops
        .iter()
        .filter(|op| matches!(op, braid_platform::LifecycleOp::Delivered(_)))
        .count();
    assert_eq!(delivered, 1, "the replay never duplicates (A2): {ops:?}");

    // A different turn (the agent resumed and a confirmed working window
    // elapsed, then needs attention again) mints a fresh identifier — the
    // two banners never share an identity. Without the confirmed window
    // the two claims are the same turn (the M38 anti-glitch: INV-14, one
    // alert per turn).
    sync_tabs(
        &rig,
        &mut reporter,
        &mut reporter_pending,
        "resume",
        &[tab(AgentStatus::Working, T0 + 6_000, 402)],
        T0 + 6_000,
    )
    .await
    .unwrap();
    sync_tabs(
        &rig,
        &mut reporter,
        &mut reporter_pending,
        "resume-confirm",
        &[tab(AgentStatus::Working, T0 + 7_500, 402)],
        T0 + 7_500,
    )
    .await
    .unwrap();
    sync_tabs(
        &rig,
        &mut reporter,
        &mut reporter_pending,
        "resume-2",
        &[tab(AgentStatus::NeedsAttention, T0 + 9_000, 402)],
        T0 + 9_000,
    )
    .await
    .unwrap();
    let recorded = rig.fake.notifier.recorded();
    assert_eq!(recorded.len(), 2, "the second turn delivered once");
    assert_ne!(
        identifier, recorded[1].identifier,
        "a new turn is a new identity (T1 stable per (session, turn, kind))"
    );
}

/// M115 T1: the remaining withdrawal triggers, each naming its reason on
/// the wire — a resumed turn (the agent working again) withdraws the
/// previous turn's banner, an archived session ends its session's banners,
/// and a repo mute clears every live banner for that repo.
#[tokio::test]
async fn resume_session_end_and_mute_withdraw_their_banners() {
    let rig = rig("triggers").await.unwrap();
    let mut app_pending: Vec<Value> = Vec::new();
    let (mut app, withdraw_event) = app_client(&rig, &mut app_pending).await.unwrap();
    let mut reporter = connect(&rig.sock).await.unwrap();
    let mut reporter_pending: Vec<Value> = Vec::new();
    handshake(&mut reporter, &mut reporter_pending, "extension")
        .await
        .unwrap();

    // Resume: the attention banner is live when the agent starts working
    // again — the turn advance withdraws it (the banner is stale: the
    // agent no longer waits).
    deliver_attention_banner(&rig, &mut reporter, &mut reporter_pending, 402, T0)
        .await
        .unwrap();
    let first = wait_event(&mut app, "notify.deliver", &mut app_pending)
        .await
        .unwrap();
    let resumed_id = first["data"]["identifier"].as_str().expect("id 1");
    sync_tabs(
        &rig,
        &mut reporter,
        &mut reporter_pending,
        "resume",
        &[tab(AgentStatus::Working, T0 + 6_000, 402)],
        T0 + 6_000,
    )
    .await
    .unwrap();
    let withdraw = wait_event(&mut app, &withdraw_event, &mut app_pending)
        .await
        .unwrap();
    assert_eq!(
        withdraw["data"]["reason"], "resume",
        "the resume withdrawal: {}",
        withdraw["data"]
    );
    assert_eq!(
        withdraw["data"]["identifiers"],
        json!([resumed_id]),
        "the previous turn's banner rides the resume withdrawal"
    );

    // Session end: a fresh banner, then the session archive ends it.
    deliver_attention_banner(&rig, &mut reporter, &mut reporter_pending, 503, T0 + 10_000)
        .await
        .unwrap();
    let second = wait_event(&mut app, "notify.deliver", &mut app_pending)
        .await
        .unwrap();
    let second_id = second["data"]["identifier"].as_str().expect("id 2");
    let session_id = session_id_of(second_id);
    assert!(
        !session_id.is_empty(),
        "the session id rides the identifier"
    );
    rig.fake.clock.set_millis(T0 + 14_000);
    send_json(
        &mut app,
        &request("a1", "session.archive", &json!({"id": session_id})),
    )
    .await
    .unwrap();
    let archive_reply = read_response(&mut app, &mut app_pending).await.unwrap();
    assert_eq!(
        archive_reply["kind"], "response",
        "session.archive must succeed: {archive_reply}"
    );
    assert_eq!(
        archive_reply["result"]["archived"], true,
        "the archive must have archived the session: {archive_reply}"
    );
    let withdraw = wait_event(&mut app, &withdraw_event, &mut app_pending)
        .await
        .unwrap();
    assert_eq!(
        withdraw["data"]["reason"], "session_end",
        "the session-end withdrawal: {}",
        withdraw["data"]
    );
    assert_eq!(
        withdraw["data"]["identifiers"],
        json!([second_id]),
        "the archived session's banner is withdrawn"
    );

    // Mute: two tabs of the same resolved repo label ("Workspace" — no git
    // fixture); the mute clears both in one withdrawal.
    deliver_attention_banner(&rig, &mut reporter, &mut reporter_pending, 604, T0 + 20_000)
        .await
        .unwrap();
    deliver_attention_banner(&rig, &mut reporter, &mut reporter_pending, 705, T0 + 21_000)
        .await
        .unwrap();
    let third = wait_event(&mut app, "notify.deliver", &mut app_pending)
        .await
        .unwrap();
    let fourth = wait_event(&mut app, "notify.deliver", &mut app_pending)
        .await
        .unwrap();
    let muted_ids = [
        third["data"]["identifier"]
            .as_str()
            .expect("id 3")
            .to_string(),
        fourth["data"]["identifier"]
            .as_str()
            .expect("id 4")
            .to_string(),
    ];
    rig.fake.clock.set_millis(T0 + 25_000);
    send_json(
        &mut app,
        &request(
            "m1",
            "repo.mute",
            &json!({"repo_name": "Workspace", "duration_ms": 1_800_000}),
        ),
    )
    .await
    .unwrap();
    let mute_reply = read_response(&mut app, &mut app_pending).await.unwrap();
    assert_eq!(mute_reply["kind"], "response", "repo.mute must succeed");
    let withdraw = wait_event(&mut app, &withdraw_event, &mut app_pending)
        .await
        .unwrap();
    assert_eq!(withdraw["data"]["reason"], "mute", "the mute withdrawal");
    let withdrawn: Vec<&str> = withdraw["data"]["identifiers"]
        .as_array()
        .expect("identifiers")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        muted_ids.iter().all(|id| withdrawn.contains(&id.as_str())),
        "both repo banners ride the mute withdrawal: {withdrawn:?}"
    );
}

/// M115 T2: transient kinds expire — a delivered `zip_ready` banner (a
/// `Passive`, non-critical kind) is withdrawn with the `expired` reason
/// once `expire_transient_ms` has passed, riding the sync burst's prune
/// pass (no new timers, INV-01). Critical kinds never expire this way.
#[tokio::test]
async fn transient_kinds_expire_after_the_configured_window() {
    let rig = rig_with("expiry", |cfg| {
        cfg.notifications.lifecycle.expire_transient_ms = 5_000;
    })
    .await
    .unwrap();
    let mut app_pending: Vec<Value> = Vec::new();
    let (mut app, withdraw_event) = app_client(&rig, &mut app_pending).await.unwrap();
    let mut reporter = connect(&rig.sock).await.unwrap();
    let mut reporter_pending: Vec<Value> = Vec::new();
    handshake(&mut reporter, &mut reporter_pending, "extension")
        .await
        .unwrap();
    // The zip-ready rhythm: two working bursts confirm the window, the
    // completion burst delivers the transient banner (the `sound_pipeline`
    // pattern).
    for (id, at) in [("s0", T0), ("s1", T0 + 1_500)] {
        sync_tabs(
            &rig,
            &mut reporter,
            &mut reporter_pending,
            id,
            &[tab(AgentStatus::Working, at, 402)],
            at,
        )
        .await
        .unwrap();
    }
    sync_tabs(
        &rig,
        &mut reporter,
        &mut reporter_pending,
        "s2",
        &[tab(AgentStatus::Completed, T0 + 1_600, 402)],
        T0 + 1_600,
    )
    .await
    .unwrap();
    let deliver = wait_event(&mut app, "notify.deliver", &mut app_pending)
        .await
        .unwrap();
    assert_eq!(deliver["data"]["kind"], "zip_ready", "the transient banner");
    let identifier = deliver["data"]["identifier"].as_str().expect("identifier");
    assert!(
        !identifier.is_empty(),
        "the transient banner carries its id"
    );

    // Past the expiry window the next burst's prune withdraws it.
    sync_tabs(
        &rig,
        &mut reporter,
        &mut reporter_pending,
        "later",
        &[tab(AgentStatus::Completed, T0 + 8_000, 402)],
        T0 + 8_000,
    )
    .await
    .unwrap();
    let withdraw = wait_event(&mut app, &withdraw_event, &mut app_pending)
        .await
        .unwrap();
    assert_eq!(
        withdraw["data"]["reason"], "expired",
        "the expiry withdrawal: {}",
        withdraw["data"]
    );
    assert_eq!(
        withdraw["data"]["identifiers"],
        json!([identifier]),
        "the expired banner's identifier is withdrawn"
    );
}

/// M115 T2: "Notification Center summary grouping" — the stamped payload
/// carries the per-notification summary argument (the localized kind
/// label) the grouped stack renders, decided daemon-side like the copy.
#[tokio::test]
async fn delivered_payloads_carry_the_summary_argument() {
    let rig = rig("summary").await.unwrap();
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
    let deliver = wait_event(&mut app, "notify.deliver", &mut app_pending)
        .await
        .unwrap();
    let summary = deliver["data"]["summary_argument"]
        .as_str()
        .expect("the summary argument is stamped");
    // INV-07: the label resolves through the catalog under the daemon's
    // locale — the test compares against the same resolution, never a
    // hard-coded string.
    let expected = braid_platform::alert_kind_label(
        braid_platform::AlertKind::NeedsAttention,
        &rust_i18n::locale(),
    );
    assert_eq!(
        summary, expected,
        "the kind's localized label rides the summary argument"
    );
}
