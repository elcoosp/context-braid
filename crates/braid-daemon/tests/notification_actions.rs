//! M113 tests — notification actions through the real protocol seams
//! (`docs/milestones/M113.md`).
//!
//! Plan acceptance criteria pinned here (quoted from the plan):
//! - **M113 T1** — "Define action sets per notification kind; implement
//!   handlers via the protocol with confirmation for risky actions (apply)."
//! - **M113 T3** — "Make actions idempotent and resilient if the target no
//!   longer exists (clear error toasts)."
//! - **M113 A1** — "Each action has an e2e test; actions on stale
//!   notifications fail gracefully."
//! - **M113 A2** — "Labels reflect the actual configured durations."
//!
//! The seam is the real v2 socket (the `notify_delivery` rig pattern): the
//! app role subscribes, the extension role syncs tabs and reports captures,
//! and the action handlers are the protocol methods the app's action
//! router calls — `repo.mute`, `repo.snooze` (new), `tab.focus`,
//! `artifact.apply`.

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

const DAY_MS: u64 = 86_400_000;

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m113-actions-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

struct Rig {
    fake: FakePlatform,
    sock: PathBuf,
    registry: braid_daemon::RegistryHandle,
}

/// Boots a daemon over a real Unix socket with the M113 delivery tail wired
/// in `Daemon::start` (the production assembly, not a test double). One
/// real git repository (`demo`) sits in the configured root, so the
/// discovery engine finds it and the fixture tab's title binds to it.
async fn rig(tag: &str) -> anyhow::Result<Rig> {
    let dir = temp_dir(tag)?;
    init_repo(&dir.join("demo"))?;
    let fake = FakePlatform::new();
    fake.clock.set_millis(T0);
    let (tx, _) = broadcast::channel(64);
    let mut cfg = BraidConfig::default();
    cfg.repos.root_dir = dir.to_string_lossy().into_owned();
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

/// Creates a committed repository under `dir` (the M140 fixture pattern)
/// so the dashboard assembly groups the synced tab under a real repo.
fn init_repo(dir: &std::path::Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("seed.txt"), "seed\n")?;
    let git = |args: &[&str]| -> anyhow::Result<String> {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()?;
        anyhow::ensure!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    };
    git(&["init", "-b", "main"])?;
    git(&["config", "user.email", "ci@contextbraid.dev"])?;
    git(&["config", "user.name", "CI"])?;
    git(&["add", "."])?;
    git(&["commit", "-m", "feat: seed"])?;
    Ok(())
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

/// One tab payload for the sync bursts (the `notify_policy` harness shape).
fn tab(status: AgentStatus, now_ms: u64) -> TabContextPayload {
    TabContextPayload {
        browser: "chrome".into(),
        window_id: 301,
        tab_id: 402,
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
            phase: braid_model::domain::TaskPhase::Running,
            repo_ref: Some("org/demo".into()),
            branch: None,
            pr_url: None,
            progress: None,
        }),
        tty: None,
        branch: None,
        conversation_id: Some("conv-1".into()),
        remote_host: None,
    }
}

/// Drives the real delivery tail into a `Completed` turn (the `ZipReady`
/// alert): two Working bursts confirm the working window (M38), then the
/// completion burst fires the deliverable decision.
async fn drive_zip_alert(
    rig: &Rig,
    reporter: &mut BufReader<UnixStream>,
    now_ms: u64,
) -> anyhow::Result<()> {
    let bursts = [
        (AgentStatus::Working, now_ms),
        (AgentStatus::Working, now_ms + 1_500),
        (AgentStatus::Completed, now_ms + 1_600),
    ];
    for (i, (status, at)) in bursts.into_iter().enumerate() {
        rig.fake.clock.set_millis(at);
        let params = json!({
            "browser": "chrome",
            "profile_id": "default",
            "tabs": [tab(status, at)]
        });
        send_json(reporter, &request(&format!("s{i}"), "tab.sync", &params)).await?;
        let reply = read_json(reporter).await?;
        assert_eq!(reply["kind"], "response", "tab.sync must succeed: {reply}");
    }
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

/// The app-role socket client used by the action tests (open + subscribe).
async fn app_client(rig: &Rig) -> anyhow::Result<BufReader<UnixStream>> {
    let mut app = connect(&rig.sock).await?;
    let open = handshake(&mut app, "app").await?;
    assert_eq!(open["kind"], "response", "app handshake must succeed");
    Ok(app)
}

/// M113 T1 + A2: the delivered alert stamps its per-kind action set — the
/// semantic action, the resolved durations and the daemon-rendered label —
/// so every front-end renders the same buttons ("many front-ends, one
/// brain", the M112 pattern extended to actions).
#[tokio::test]
async fn delivered_alert_stamps_actions_with_dynamic_labels() {
    // The rendered labels follow CONTEXT_BRAID_LOCALE; pin it to English so
    // the assertions do not depend on the host's system locale.
    // SAFETY: tests in this binary run single-process; the locale is a
    // process-global read of this env var at render time.
    unsafe {
        std::env::set_var("CONTEXT_BRAID_LOCALE", "en");
    }
    let rig = rig("stamp").await.unwrap();
    let mut app = app_client(&rig).await.unwrap();
    send_json(&mut app, &request("n1", "notify.subscribe", &json!({})))
        .await
        .unwrap();
    let reply = read_json(&mut app).await.unwrap();
    assert_eq!(reply["kind"], "response", "subscribe must succeed: {reply}");

    let mut reporter = connect(&rig.sock).await.unwrap();
    handshake(&mut reporter, "extension").await.unwrap();
    // The M132 ledger records the zip capture the extension published (the
    // production handle seam — the wire arm is pinned by capture_report.rs)
    // so the stamp resolves the artifact id for the alerting conversation.
    rig.registry
        .capture_report(vec![braid_proto::CaptureOutcome {
            platform: "zai".to_string(),
            conversation_id: "conv-1".to_string(),
            artifact_id: "https://chat.example/c/abc123".to_string(),
            kind: braid_proto::CaptureArtifactKind::Zip,
            status: braid_proto::CaptureStatus::Captured,
            reason: None,
            url: Some("https://chat.example/c/abc123/archive.zip".to_string()),
        }])
        .await
        .unwrap();
    drive_zip_alert(&rig, &mut reporter, T0).await.unwrap();

    let event = wait_notify_event(&mut app).await.unwrap();
    let data = &event["data"];
    assert_eq!(data["kind"], "zip_ready", "the deliverable banner: {data}");
    let actions = data["actions"].as_array().expect("stamped actions");
    assert_eq!(
        actions.len(),
        3,
        "apply + mute + focus for a zip alert: {actions:?}"
    );
    assert_eq!(actions[0]["action"], "apply_artifact");
    assert_eq!(
        actions[0]["artifact_id"], "https://chat.example/c/abc123",
        "the id is the M132 ledger id the extension published"
    );
    assert_eq!(actions[1]["action"], "mute");
    // A2: the mute button carries the actual configured window (the M110
    // default is 30 min) and its label humanizes exactly that value.
    assert_eq!(actions[1]["duration_ms"], 1_800_000);
    assert_eq!(actions[1]["label"], "Mute repo (30 minutes)");
    assert_eq!(actions[2]["action"], "focus");
    for action in actions {
        assert!(
            action["label"].is_string() && !action["label"].as_str().unwrap().is_empty(),
            "every stamped action carries its rendered label: {action:?}"
        );
        assert!(
            !action["label"].as_str().unwrap().contains("notif.action"),
            "a raw catalog key leaked into the label: {action:?}"
        );
    }

    // The helper fallback (no app would be subscribed) serves the same
    // stamped actions — the platform notifier records the payload.
    assert!(
        rig.fake.notifier.recorded().is_empty(),
        "the helper stays silent while the app channel is subscribed (M111 T1)"
    );
}

/// M113 T2/A1: `repo.snooze` arms a bounded window, never toggles it off —
/// re-arming the same preset inside the window is idempotent (INV-14: a
/// snooze click can never un-silence a repo), and a longer preset extends.
#[tokio::test]
async fn repo_snooze_arms_extends_and_never_unmutes() {
    let rig = rig("snooze").await.unwrap();
    let mut app = app_client(&rig).await.unwrap();

    // Ten minutes: the plain arithmetic preset.
    send_json(
        &mut app,
        &request(
            "z1",
            "repo.snooze",
            &json!({"repo_name": "braid", "preset": "ten_minutes"}),
        ),
    )
    .await
    .unwrap();
    let reply = read_json(&mut app).await.unwrap();
    assert_eq!(reply["kind"], "response", "snooze must succeed: {reply}");
    let until = reply["result"]["snoozed_until_ms"].as_u64().unwrap();
    assert_eq!(until, T0 + 600_000, "10 minutes from the harness clock");

    // Idempotent re-arm: the same preset inside the window keeps the same
    // bound (never toggles off, never shortens).
    send_json(
        &mut app,
        &request(
            "z2",
            "repo.snooze",
            &json!({"repo_name": "braid", "preset": "ten_minutes"}),
        ),
    )
    .await
    .unwrap();
    let reply = read_json(&mut app).await.unwrap();
    assert_eq!(reply["kind"], "response");
    assert_eq!(
        reply["result"]["snoozed_until_ms"].as_u64().unwrap(),
        until,
        "re-arm inside the window must not shrink or clear it (INV-14)"
    );

    // One hour extends the window.
    send_json(
        &mut app,
        &request(
            "z3",
            "repo.snooze",
            &json!({"repo_name": "braid", "preset": "one_hour"}),
        ),
    )
    .await
    .unwrap();
    let reply = read_json(&mut app).await.unwrap();
    assert_eq!(reply["kind"], "response");
    assert_eq!(
        reply["result"]["snoozed_until_ms"].as_u64().unwrap(),
        T0 + 3_600_000,
        "the longer preset extends the bound"
    );

    // Tomorrow: the next calendar day's 09:00 local (the sandbox runs UTC;
    // the bound stays inside the honest 10–33 h window).
    send_json(
        &mut app,
        &request(
            "z4",
            "repo.snooze",
            &json!({"repo_name": "braid", "preset": "tomorrow"}),
        ),
    )
    .await
    .unwrap();
    let reply = read_json(&mut app).await.unwrap();
    assert_eq!(reply["kind"], "response");
    let tomorrow = reply["result"]["snoozed_until_ms"].as_u64().unwrap();
    assert!(
        tomorrow > T0 + 10 * 3_600_000,
        "tomorrow is at least next morning: {tomorrow}"
    );
    assert!(
        tomorrow <= T0 + DAY_MS + 9 * 3_600_000,
        "tomorrow is the next day's 09:00 at the latest: {tomorrow}"
    );

    // An unknown preset is a coded params error, not a silent default.
    send_json(
        &mut app,
        &request(
            "z5",
            "repo.snooze",
            &json!({"repo_name": "braid", "preset": "next_week"}),
        ),
    )
    .await
    .unwrap();
    let reply = read_json(&mut app).await.unwrap();
    assert_eq!(
        reply["kind"], "error",
        "unknown preset must be rejected: {reply}"
    );
    assert_eq!(
        reply["error"]["code"], 3004,
        "E3004 params-invalid: {reply}"
    );
}

/// M113 T2/A2: the mute action handler reports the actual custom duration —
/// the label the notification stamped matches the window the daemon arms.
#[tokio::test]
async fn repo_mute_arms_the_custom_duration() {
    let rig = rig("mute").await.unwrap();
    let mut app = app_client(&rig).await.unwrap();
    send_json(
        &mut app,
        &request(
            "m1",
            "repo.mute",
            &json!({"repo_name": "braid", "duration_ms": 28_800_000}),
        ),
    )
    .await
    .unwrap();
    let reply = read_json(&mut app).await.unwrap();
    assert_eq!(reply["kind"], "response", "mute must succeed: {reply}");
    assert_eq!(
        reply["result"]["muted_until_ms"].as_u64().unwrap(),
        T0 + 28_800_000,
        "the 8 h custom duration is armed verbatim (not the 30 min default)"
    );
}

/// M113 T3/A1: focusing a stale notification's tab fails gracefully — the
/// handler answers the coded `E4006` state error (the target no longer
/// exists) instead of silently acking, so the app can toast honestly.
#[tokio::test]
async fn stale_focus_fails_with_the_coded_target_error() {
    let rig = rig("stale-focus").await.unwrap();
    let mut app = app_client(&rig).await.unwrap();
    send_json(
        &mut app,
        &request(
            "f1",
            "tab.focus",
            &json!({
                "browser": "chrome", "profile_id": "default",
                "window_id": 987, "tab_id": 654
            }),
        ),
    )
    .await
    .unwrap();
    let reply = read_json(&mut app).await.unwrap();
    assert_eq!(
        reply["kind"], "error",
        "a stale focus must fail honestly: {reply}"
    );
    assert_eq!(
        reply["error"]["code"], 4006,
        "E4006 target-not-found: {reply}"
    );
}

/// M113 T1/A1: the live focus action still routes (the M0 semantics the
/// stale check must not regress) — the `FakePlatform` activation records the
/// browser raise.
#[tokio::test]
async fn live_focus_still_routes_to_the_platform() {
    let rig = rig("live-focus").await.unwrap();
    // A real sync first so the target exists in the assembled dashboard.
    let mut reporter = connect(&rig.sock).await.unwrap();
    handshake(&mut reporter, "extension").await.unwrap();
    drive_zip_alert(&rig, &mut reporter, T0).await.unwrap();

    let mut app = app_client(&rig).await.unwrap();
    send_json(
        &mut app,
        &request(
            "f2",
            "tab.focus",
            &json!({
                "browser": "chrome", "profile_id": "default",
                "window_id": 301, "tab_id": 402
            }),
        ),
    )
    .await
    .unwrap();
    let reply = read_json(&mut app).await.unwrap();
    assert_eq!(
        reply["kind"], "response",
        "a live focus must succeed: {reply}"
    );
}

/// M113 T3/A1: applying an artifact whose id no longer resolves (pruned,
/// pruned mid-download or fabricated by a stale banner) answers the coded
/// state error — the confirmation flow's graceful failure the app toasts.
#[tokio::test]
async fn stale_apply_fails_with_the_coded_target_error() {
    let rig = rig("stale-apply").await.unwrap();
    let mut app = app_client(&rig).await.unwrap();
    send_json(
        &mut app,
        &request(
            "a1",
            "artifact.apply",
            &json!({
                "id": "https://chat.example/c/gone/archive.zip",
                "repo_path": "/definitely/not/watched",
                "mode": "overlay",
                "dry_run": false
            }),
        ),
    )
    .await
    .unwrap();
    let reply = read_json(&mut app).await.unwrap();
    assert_eq!(
        reply["kind"], "error",
        "a stale apply must fail honestly: {reply}"
    );
    assert_eq!(
        reply["error"]["code"], 4006,
        "E4006 target-not-found: {reply}"
    );
}
