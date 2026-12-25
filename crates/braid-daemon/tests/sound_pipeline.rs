//! M114 tests — the sound pipeline through the real protocol seams
//! (`docs/milestones/M114.md`).
//!
//! Plan acceptance criteria pinned here (quoted from the plan):
//! - **M114 A1** — "Exactly one sound per notification; none when the
//!   system suppresses the notification."
//! - **M114 A2** — "Sounds configurable per kind and per policy."
//! - **M114 T2** — "In-app preview in settings; rate-limit rapid repeats."
//! - **M114 T3** — "Respect Focus/DND via the notification system rather
//!   than bypassing." (A `Passive` interruption is system-suppressed, so
//!   the stamped sound is silent.)
//!
//! The seam is the real v2 socket (the `notification_actions` rig pattern):
//! the app role subscribes and receives the `notify.deliver` push carrying
//! the daemon-stamped payload — the same JSON the macOS app channel and the
//! one-shot helper render.

use braid_model::config_notify::SoundChoice;
use braid_model::{AgentStatus, BraidConfig, TabContextPayload};
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

/// 2026-12-13T10:30:00Z (the `notify_policy` harness epoch).
const T0: u64 = 1_797_157_800_000;

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m114-sound-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

struct Rig {
    fake: FakePlatform,
    sock: PathBuf,
}

/// Boots a daemon over a real Unix socket with the production delivery tail
/// wired in `Daemon::start` (not a test double). No git fixture is needed —
/// the sound assertions read the stamped payload, not the repo label.
async fn rig(tag: &str) -> anyhow::Result<Rig> {
    rig_with(tag, |_| {}).await
}

/// Like [`rig`] but lets the test shape the config before boot (the M114
/// per-kind sound map rides the same `NotificationsConfig` the daemon runs).
async fn rig_with(tag: &str, shape: impl FnOnce(&mut BraidConfig)) -> anyhow::Result<Rig> {
    let dir = temp_dir(tag)?;
    let fake = FakePlatform::new();
    fake.clock.set_millis(T0);
    let (tx, _) = broadcast::channel(64);
    let mut cfg = BraidConfig::default();
    cfg.repos.root_dir = dir.to_string_lossy().into_owned();
    shape(&mut cfg);
    let daemon = braid_daemon::Daemon::start(cfg, tx, fake.handles()).await?;
    let _registry = daemon.registry.clone();
    let sock = temp_dir(&format!("{tag}-sock"))?.join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    tokio::spawn(async move {
        let _ = braid_daemon::server::serve(listener, daemon.registry).await;
    });
    Ok(Rig { fake, sock })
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

async fn read_json(reader: &mut BufReader<UnixStream>) -> anyhow::Result<Value> {
    let mut line = String::new();
    let n = reader.read_line(&mut line).await?;
    if n == 0 {
        anyhow::bail!("connection closed");
    }
    Ok(serde_json::from_str(line.trim())?)
}

async fn handshake(reader: &mut BufReader<UnixStream>, role: &str) -> anyhow::Result<Value> {
    send_json(
        reader,
        &json!({
            "v": 2, "id": "h", "kind": "request", "method": "session.open",
            "params": {"role": role, "accept": ["v2"]}
        }),
    )
    .await?;
    read_json(reader).await
}

fn request(id: &str, method: &str, params: &Value) -> Value {
    json!({"v": 2, "id": id, "kind": "request", "method": method, "params": params})
}

/// One tab payload for the sync bursts (the `notification_actions` shape);
/// `tab_id` varies so two alerts never share a dedup id. `conversation`
/// varies too — the M72 session identity keys the alert dedup id on the
/// conversation (`session|<id>|<epoch>|<kind>`), so two tabs reporting the
/// same conversation id are one session and the exactly-once gate (INV-14)
/// absorbs the second alert before the M114 sound gate could see it (the
/// stale fixture was the known-red `rapid_repeats_rate_limit_to_silent`,
/// repaired per the M126 hand-off).
fn tab(
    status: AgentStatus,
    now_ms: u64,
    tab_id: i64,
    phase: braid_model::domain::TaskPhase,
) -> TabContextPayload {
    tab_in_conversation(status, now_ms, tab_id, phase, "conv-1")
}

/// The same payload shape with an explicit conversation id.
fn tab_in_conversation(
    status: AgentStatus,
    now_ms: u64,
    tab_id: i64,
    phase: braid_model::domain::TaskPhase,
    conversation: &str,
) -> TabContextPayload {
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
        task: Some(braid_model::domain::TaskHints {
            task_id: "t-1".into(),
            phase,
            repo_ref: Some("org/demo".into()),
            branch: None,
            pr_url: None,
            progress: None,
        }),
        tty: None,
        branch: None,
        conversation_id: Some(conversation.into()),
        remote_host: None,
    }
}

/// One sync burst that reports `tabs` at `now_ms` (the reporter role).
async fn sync_tabs(
    rig: &Rig,
    reporter: &mut BufReader<UnixStream>,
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
    let reply = read_json(reporter).await?;
    assert_eq!(reply["kind"], "response", "tab.sync must succeed: {reply}");
    Ok(())
}

async fn wait_notify_event(reader: &mut BufReader<UnixStream>) -> anyhow::Result<Value> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        anyhow::ensure!(
            tokio::time::Instant::now() < deadline,
            "no notify.deliver event arrived"
        );
        let mut line = String::new();
        let read =
            tokio::time::timeout(Duration::from_millis(500), reader.read_line(&mut line)).await;
        let Ok(Ok(count)) = read else { continue };
        if count == 0 {
            anyhow::bail!("connection closed while waiting for notify.deliver");
        }
        let value: Value = serde_json::from_str(line.trim())?;
        if value["event"] == "notify.deliver" {
            return Ok(value);
        }
    }
}

/// The app-role socket client (open + subscribe), the `notification_actions`
/// harness shape.
async fn app_client(rig: &Rig) -> anyhow::Result<BufReader<UnixStream>> {
    let mut app = connect(&rig.sock).await?;
    let open = handshake(&mut app, "app").await?;
    assert_eq!(open["kind"], "response", "app handshake must succeed");
    send_json(&mut app, &request("n1", "notify.subscribe", &json!({}))).await?;
    let reply = read_json(&mut app).await?;
    assert_eq!(reply["kind"], "response", "subscribe must succeed: {reply}");
    Ok(app)
}

/// M114 A2 + T1: the daemon resolves `[notifications.sound]` and stamps the
/// payload — a per-kind `silent` choice silences exactly that kind, a kind
/// without an override keeps the system sound, and a `Passive` kind (the
/// system suppresses those banners) never sounds (T3/A1). The app channel
/// and the one-shot helper render the same stamped value.
#[tokio::test]
async fn delivered_alerts_stamp_the_configured_sound() {
    let rig = rig_with("stamp", |cfg| {
        cfg.notifications
            .sound
            .per_kind
            .insert("needs_attention".to_string(), SoundChoice::Silent);
    })
    .await
    .unwrap();
    let mut app = app_client(&rig).await.unwrap();
    let mut reporter = connect(&rig.sock).await.unwrap();
    handshake(&mut reporter, "extension").await.unwrap();

    // A NeedsAttention alert with a per-kind `silent` choice stamps silent…
    // (a warm-up burst first: the first-seen dedup swallows the initial
    // sight of the tab, exactly like the M113 harness).
    sync_tabs(
        &rig,
        &mut reporter,
        "warm",
        &[tab(
            AgentStatus::Working,
            T0,
            402,
            braid_model::domain::TaskPhase::Running,
        )],
        T0,
    )
    .await
    .unwrap();
    sync_tabs(
        &rig,
        &mut reporter,
        "s0",
        &[tab(
            AgentStatus::NeedsAttention,
            T0 + 1_500,
            402,
            braid_model::domain::TaskPhase::Running,
        )],
        T0 + 1_500,
    )
    .await
    .unwrap();
    let event = wait_notify_event(&mut app).await.unwrap();
    assert_eq!(
        event["data"]["kind"], "needs_attention",
        "the attention banner: {event}"
    );
    assert_eq!(
        event["data"]["sound"], "silent",
        "the per-kind silent choice is stamped (A2)"
    );

    // …and a TaskReview alert (Active) without an override keeps the
    // system sound, so exactly the configured kind is muted.
    sync_tabs(
        &rig,
        &mut reporter,
        "s1",
        &[tab(
            AgentStatus::Working,
            T0 + 10_000,
            402,
            braid_model::domain::TaskPhase::WaitingReview,
        )],
        T0 + 10_000,
    )
    .await
    .unwrap();
    let event = wait_notify_event(&mut app).await.unwrap();
    assert_eq!(
        event["data"]["kind"], "task_review",
        "the review banner: {event}"
    );
    assert_eq!(
        event["data"]["sound"], "system",
        "no override → the system sound (A2)"
    );
}

/// M114 A1/T3: a `Passive` interruption is system-suppressed — the stamped
/// sound is silent even though no per-kind override asked for it.
#[tokio::test]
async fn passive_kinds_never_carry_a_sound() {
    let rig = rig("passive").await.unwrap();
    let mut app = app_client(&rig).await.unwrap();
    let mut reporter = connect(&rig.sock).await.unwrap();
    handshake(&mut reporter, "extension").await.unwrap();
    // The zip-ready alert (a Passive kind): three bursts confirm the working
    // window, the completion burst fires the deliverable alert.
    let bursts = [
        (AgentStatus::Working, T0, "s0"),
        (AgentStatus::Working, T0 + 1_500, "s1"),
        (AgentStatus::Completed, T0 + 1_600, "s2"),
    ];
    for (status, at, id) in bursts {
        sync_tabs(
            &rig,
            &mut reporter,
            id,
            &[tab(
                status,
                at,
                402,
                braid_model::domain::TaskPhase::Running,
            )],
            at,
        )
        .await
        .unwrap();
    }
    let event = wait_notify_event(&mut app).await.unwrap();
    assert_eq!(event["data"]["kind"], "zip_ready", "the deliverable banner");
    assert_eq!(
        event["data"]["interruption"], "passive",
        "the M112 level the delivery tail computed"
    );
    assert_eq!(
        event["data"]["sound"], "silent",
        "a system-suppressed banner never sounds (A1)"
    );
}

/// M114 T2: "rate-limit rapid repeats" — a second audible alert for the
/// same repo+kind inside the rate window stamps silent (the banner still
/// posts), while a different kind keeps its sound.
#[tokio::test]
async fn rapid_repeats_rate_limit_to_silent() {
    let rig = rig_with("rate", |cfg| {
        cfg.notifications.sound.rate_limit_ms = 60_000;
    })
    .await
    .unwrap();
    let mut app = app_client(&rig).await.unwrap();
    let mut reporter = connect(&rig.sock).await.unwrap();
    handshake(&mut reporter, "extension").await.unwrap();

    // Two distinct tabs in separate bursts (distinct dedup ids — the
    // conversations differ, the M72 session grammar — but the same
    // resolved repo label): the first alert sounds, the second — inside
    // the rate window — stamps silent. The warm-up bursts clear the
    // first-seen gate per tab.
    sync_tabs(
        &rig,
        &mut reporter,
        "warm",
        &[
            tab(
                AgentStatus::Working,
                T0,
                402,
                braid_model::domain::TaskPhase::Running,
            ),
            tab(
                AgentStatus::Working,
                T0,
                503,
                braid_model::domain::TaskPhase::Running,
            ),
        ],
        T0,
    )
    .await
    .unwrap();
    sync_tabs(
        &rig,
        &mut reporter,
        "s0",
        &[tab(
            AgentStatus::NeedsAttention,
            T0 + 1_500,
            402,
            braid_model::domain::TaskPhase::Running,
        )],
        T0 + 1_500,
    )
    .await
    .unwrap();
    sync_tabs(
        &rig,
        &mut reporter,
        "s1",
        &[tab_in_conversation(
            AgentStatus::NeedsAttention,
            T0 + 3_000,
            503,
            braid_model::domain::TaskPhase::Running,
            "conv-2",
        )],
        T0 + 3_000,
    )
    .await
    .unwrap();
    let first = wait_notify_event(&mut app).await.unwrap();
    let second = wait_notify_event(&mut app).await.unwrap();
    let sounds = [
        first["data"]["sound"].clone(),
        second["data"]["sound"].clone(),
    ];
    assert!(
        sounds.contains(&json!("system")),
        "the first audible alert plays the system sound: {sounds:?}"
    );
    assert!(
        sounds.contains(&json!("silent")),
        "the rapid repeat is rate-limited to silent (T2): {sounds:?}"
    );
}

/// M114 T2: "In-app preview in settings" — the settings window's preview
/// button rides the real `sound.preview` method: the daemon resolves the
/// configured choice for the requested kind and delivers the preview banner
/// through the production notifier, so the user hears exactly what the
/// alert will sound like.
#[tokio::test]
async fn sound_preview_delivers_the_resolved_sound() {
    let rig = rig_with("preview", |cfg| {
        cfg.notifications
            .sound
            .per_kind
            .insert("task_review".to_string(), SoundChoice::Silent);
    })
    .await
    .unwrap();
    let mut client = connect(&rig.sock).await.unwrap();
    handshake(&mut client, "app").await.unwrap();

    send_json(
        &mut client,
        &request("p1", "sound.preview", &json!({"kind": "task_review"})),
    )
    .await
    .unwrap();
    let reply = read_json(&mut client).await.unwrap();
    assert_eq!(reply["kind"], "response", "preview must succeed: {reply}");
    assert_eq!(
        reply["result"]["sound"], "silent",
        "the resolved per-kind choice rides the result (A2)"
    );
    assert_eq!(
        reply["result"]["kind"], "task_review",
        "the echoed kind pins the preview: {reply}"
    );

    // No app is subscribed to notifications, so the preview banner falls
    // back to the platform notifier (the M111 routing) — the recorded
    // payload carries the resolved sound and the localized preview copy.
    let recorded = rig.fake.notifier.recorded();
    assert_eq!(recorded.len(), 1, "the preview banner was delivered");
    let payload = &recorded[0];
    assert_eq!(
        payload.sound,
        braid_platform::NotificationSound::Silent,
        "the preview payload carries the resolved sound"
    );
    assert_eq!(payload.kind, braid_platform::AlertKind::TaskReview);
    let rendered = payload.rendered.as_ref().expect("stamped preview copy");
    assert_eq!(rendered.title, "Sound preview");
    assert!(
        rendered.body.contains("PR ready for review"),
        "the body names the kind's localized label: {}",
        rendered.body
    );
}

/// M114 T2 (A2): an unknown preview kind is the coded params rejection —
/// the settings picker only offers real kinds, and a stale client cannot
/// make the daemon guess.
#[tokio::test]
async fn unknown_preview_kind_fails_with_the_coded_error() {
    let rig = rig("unknown-kind").await.unwrap();
    let mut client = connect(&rig.sock).await.unwrap();
    handshake(&mut client, "app").await.unwrap();
    send_json(
        &mut client,
        &request("p2", "sound.preview", &json!({"kind": "not_a_kind"})),
    )
    .await
    .unwrap();
    let reply = read_json(&mut client).await.unwrap();
    assert_eq!(
        reply["kind"], "error",
        "an unknown kind is an error: {reply}"
    );
    assert_eq!(
        reply["error"]["code"], 3004,
        "the params-schema code (E3004): {reply}"
    );
}
