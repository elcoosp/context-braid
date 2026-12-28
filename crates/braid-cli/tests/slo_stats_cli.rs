//! M165 T1 (`docs/milestones/M165.md`) — the reliability SLOs exposed in
//! `braid stats`, pinned end-to-end through the **real binary**.
//!
//! > **T1.** Define SLOs measured locally (e.g. crash-free days ≥ 99.9 %,
//! > successful focus ≥ 99 %, notification delivery success ≥ 99.5 %,
//! > reconnect time p95 < 3 s) and expose them in `braid stats`.
//!
//! The suite drives real v2 traffic over a real `AF_UNIX` socket into an
//! in-process daemon — a `tab.focus` outcome, and an `app`-role client that
//! subscribes, drops and reconnects — then reads the fold back through
//! `braid stats --slo --json` and the default text listing. The reconnect
//! clock is the daemon's: it starts when a subscribed connection drops and
//! stops at the role's next handshake, so the measured p95 is a real
//! duration, not a planted number.

use anyhow::{Context as _, Result, ensure};
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

struct Harness {
    root: PathBuf,
    socket: PathBuf,
    runtime: tokio::runtime::Runtime,
}

impl Harness {
    fn start(tag: &str) -> Result<Self> {
        let root =
            std::env::temp_dir().join(format!("braid-m165-slo-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root)?;
        // A real repository under the repos root so the dashboard assembly
        // groups the synced tab under a project (the focus decision reads
        // the assembled dashboard, never the raw tab set).
        let repo = root.join("demo");
        std::fs::create_dir_all(&repo)?;
        std::fs::write(repo.join("seed.txt"), b"seed\n")?;
        for args in [
            &["init", "-b", "main"][..],
            &["config", "user.email", "ci@contextbraid.dev"],
            &["config", "user.name", "CI"],
            &["add", "."],
            &["commit", "-q", "-m", "feat: seed"],
        ] {
            let out = Command::new("git")
                .args(args)
                .current_dir(&repo)
                .output()
                .context("running git")?;
            ensure!(
                out.status.success(),
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        let socket = root.join("braid.sock");
        let platform = FakePlatform::new();
        platform.clock.set_millis(1_700_000_000_000);
        let mut config = braid_model::BraidConfig::default();
        config.daemon.socket_path = socket.to_string_lossy().into_owned();
        config.repos.root_dir = root.to_string_lossy().into_owned();
        let runtime = tokio::runtime::Runtime::new().context("building the test runtime")?;
        runtime.block_on(async {
            let (push_tx, _) = tokio::sync::broadcast::channel(16);
            let daemon = braid_daemon::Daemon::start(config, push_tx, platform.handles()).await?;
            let listener = UnixListener::bind(&socket)?;
            let registry = daemon.registry.clone();
            tokio::spawn(async move {
                let _ = braid_daemon::server::serve(listener, registry).await;
            });
            Ok::<(), anyhow::Error>(())
        })?;
        Ok(Self {
            root,
            socket,
            runtime,
        })
    }

    /// `braid stats …` through the shipped binary against this daemon.
    fn stats(&self, args: &[&str]) -> Result<(String, String)> {
        let output = Command::new(env!("CARGO_BIN_EXE_braid"))
            .arg("stats")
            .arg("--socket")
            .arg(&self.socket)
            .args(args)
            .env("CONTEXT_BRAID_CONFIG_FILE", self.root.join("absent.toml"))
            .env("CONTEXT_BRAID_RUN_DIR", &self.root)
            .output()
            .context("running braid stats")?;
        Ok((
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ))
    }
}

async fn send(reader: &mut BufReader<UnixStream>, envelope: &Value) -> Result<()> {
    let stream = reader.get_mut();
    stream.write_all(envelope.to_string().as_bytes()).await?;
    stream.write_all(b"\n").await?;
    stream.flush().await?;
    Ok(())
}

async fn recv(reader: &mut BufReader<UnixStream>) -> Result<Value> {
    let mut line = String::new();
    let read = reader.read_line(&mut line).await?;
    ensure!(read > 0, "the daemon closed the connection before replying");
    Ok(serde_json::from_str(line.trim())?)
}

async fn open(reader: &mut BufReader<UnixStream>, role: &str) -> Result<Value> {
    send(
        reader,
        &json!({"v": 2, "id": "open", "kind": "request", "method": "session.open",
                 "params": {"role": role, "accept": ["v2"]}}),
    )
    .await?;
    recv(reader).await
}

/// Sends one request and reads past pushed events (the §7 pump feeds the
/// same stream) until the reply with the request's id arrives.
async fn call(
    reader: &mut BufReader<UnixStream>,
    id: &str,
    method: &str,
    params: Value,
) -> Result<Value> {
    send(
        reader,
        &json!({"v": 2, "id": id, "kind": "request", "method": method, "params": params}),
    )
    .await?;
    loop {
        let reply = recv(reader).await?;
        if reply["kind"] != "event" && reply["id"] == id {
            return Ok(reply);
        }
    }
}

/// One `app`-role client that subscribes to the dashboard (a persistent
/// client, REQ-036), then drops.
async fn subscribed_app_drop(socket: &Path) -> Result<()> {
    let stream = UnixStream::connect(socket).await?;
    let mut reader = BufReader::new(stream);
    let handshake = open(&mut reader, "app").await?;
    ensure!(
        handshake["kind"] == "response",
        "app handshake: {handshake}"
    );
    let reply = call(&mut reader, "s1", "dashboard.subscribe", json!({})).await?;
    ensure!(reply["kind"] == "response", "subscribe: {reply}");
    ensure!(
        reply["result"]["id"].is_string() || reply["result"]["subscription_id"].is_string(),
        "a subscription id rides the reply: {reply}"
    );
    // Drop the socket: the serving loop sees EOF and notes the drop.
    drop(reader);
    Ok(())
}

fn slo_rows(stdout: &str) -> Result<Vec<Value>> {
    Ok(serde_json::from_str::<Vec<Value>>(stdout.trim())?)
}

/// The row for `id`; the test fails with the whole table when it is absent.
fn row<'a>(rows: &'a [Value], id: &str) -> Result<&'a Value> {
    rows.iter()
        .find(|row| row["id"] == id)
        .with_context(|| format!("SLO {id} missing: {rows:?}"))
}

/// T1: `braid stats --slo --json` prints the four objectives with targets
/// and verdicts; before any traffic every verdict is `no_data` (never a
/// flattering pass), and after real traffic the focus and reconnect SLOs
/// fold real observations.
#[test]
fn slo_table_folds_live_traffic_through_the_real_binary() -> Result<()> {
    let harness = Harness::start("fold")?;

    // Before traffic: honest absence.
    let (stdout, stderr) = harness.stats(&["--slo", "--json"])?;
    ensure!(stderr.is_empty(), "stderr: {stderr}");
    let rows = slo_rows(&stdout)?;
    assert_eq!(rows.len(), 4, "M165 T1 names four SLOs: {rows:?}");
    for id in [
        "focus_success",
        "notify_delivery_success",
        "reconnect_p95_ms",
    ] {
        assert_eq!(
            row(&rows, id)?["verdict"],
            "no_data",
            "{id}: {:?}",
            row(&rows, id)?
        );
    }
    assert_eq!(
        row(&rows, "crash_free_days")?["target"],
        ">= 99.9 % of days crash-free (30-day window)"
    );
    assert_eq!(
        row(&rows, "focus_success")?["target"],
        ">= 99 % of tab.focus outcomes succeed"
    );
    assert_eq!(
        row(&rows, "notify_delivery_success")?["target"],
        ">= 99.5 % of notifications delivered"
    );
    assert_eq!(row(&rows, "reconnect_p95_ms")?["target"], "p95 < 3000 ms");

    // Real traffic: one focus from the app role (the Act capability).
    harness.runtime.block_on(async {
        let stream = UnixStream::connect(&harness.socket).await?;
        let mut reader = BufReader::new(stream);
        open(&mut reader, "app").await?;
        let mut tab = braid_daemon::chaos::probe_tab(402);
        tab.window_id = 301;
        tab.title = "demo — agent".to_string();
        tab.updated_at_ms = 1_700_000_000_000;
        tab.task = Some(braid_model::domain::TaskHints {
            task_id: "t-1".to_string(),
            phase: braid_model::domain::TaskPhase::Running,
            repo_ref: Some("org/demo".to_string()),
            branch: None,
            pr_url: None,
            progress: None,
        });
        let sync = call(
            &mut reader,
            "t1",
            "tab.sync",
            json!({"browser": "chrome", "profile_id": "default", "tabs": [tab]}),
        )
        .await?;
        ensure!(sync["kind"] == "response", "tab.sync: {sync}");
        // One focus of a live tab (the platform accepts it) …
        let ok = call(
            &mut reader,
            "f1",
            "tab.focus",
            json!({"browser": "chrome", "window_id": 301, "tab_id": 402}),
        )
        .await?;
        ensure!(ok["kind"] == "response", "tab.focus of a live tab: {ok}");
        // … and one of a tab that does not exist (E4006): a real failed
        // outcome, so the rate folds a real miss.
        let refused = call(
            &mut reader,
            "f2",
            "tab.focus",
            json!({"browser": "chrome", "window_id": 1, "tab_id": 99}),
        )
        .await?;
        ensure!(
            refused["error"]["code"] == 4006,
            "unknown tab is refused: {refused}"
        );
        // A subscribed app client drops …
        subscribed_app_drop(&harness.socket).await?;
        // … and reconnects after a real pause: the reconnect observation
        // must be at least the pause long (the daemon's own clock).
        tokio::time::sleep(Duration::from_millis(120)).await;
        let stream = UnixStream::connect(&harness.socket).await?;
        let mut reader = BufReader::new(stream);
        let handshake = open(&mut reader, "app").await?;
        ensure!(
            handshake["kind"] == "response",
            "app re-handshake: {handshake}"
        );
        Ok::<(), anyhow::Error>(())
    })?;

    let (stdout, _) = harness.stats(&["--slo", "--json"])?;
    let rows = slo_rows(&stdout)?;
    let focus = row(&rows, "focus_success")?;
    assert_eq!(
        focus["verdict"], "missed",
        "one refusal in two is 50 %: {focus}"
    );
    assert_eq!(focus["measured"], "50.0 % (1/2 focus outcomes)");
    let reconnect = row(&rows, "reconnect_p95_ms")?;
    assert_eq!(reconnect["verdict"], "met", "{reconnect}");
    let measured = reconnect["measured"].as_str().unwrap_or_default();
    assert!(
        measured.starts_with("p95 ") && measured.ends_with("(1 reconnect(s))"),
        "{measured}"
    );
    let ms: f64 = measured
        .trim_start_matches("p95 ")
        .split(' ')
        .next()
        .unwrap_or_default()
        .parse()
        .unwrap_or_default();
    assert!(
        ms >= 100.0,
        "the reconnect spans the real pause, measured {ms} ms"
    );
    assert!(ms < 3_000.0, "within the SLO: {ms} ms");
    // A CLI one-shot (this very `braid stats`) never counts as a reconnect.
    assert!(!row(&rows, "notify_delivery_success")?["verdict"].is_null());

    // The default text listing carries the SLO table too.
    let (text, _) = harness.stats(&[])?;
    assert!(
        text.contains("Reliability SLOs (M165, measured locally):"),
        "{text}"
    );
    assert!(text.contains("focus_success"), "{text}");
    assert!(text.contains("[missed ] focus_success"), "{text}");
    assert!(
        text.contains("remedy: braid doctor (tcc.accessibility)"),
        "{text}"
    );
    assert!(text.contains("[  met  ] reconnect_p95_ms"), "{text}");

    std::fs::remove_dir_all(&harness.root)?;
    Ok(())
}

/// A missed objective names its remedy in the text listing (the doctor is
/// the self-healing path, M165 T2).
#[test]
fn a_missed_slo_names_its_remedy() -> Result<()> {
    let out = braid_daemon::slo::fold(&braid_daemon::slo::SloInputs {
        metrics: braid_proto::v2::MetricsGetResult {
            metrics: vec![braid_proto::v2::MetricSample {
                name: braid_daemon::slo::CLIENT_RECONNECT_MS.to_string(),
                labels: std::collections::BTreeMap::default(),
                kind: "histogram".to_string(),
                value: None,
                count: Some(3),
                sum_ms: None,
                p50_ms: None,
                p95_ms: Some(9_000.0),
                p99_ms: None,
                max_ms: None,
            }],
            safe_mode: false,
        },
        crash_report_ms: Vec::new(),
        now_ms: 86_400_000,
    });
    assert_eq!(out[3].verdict, braid_daemon::slo::SloVerdict::Missed);
    assert!(out[3].remedy.contains("daemon.alive"));
    Ok(())
}
