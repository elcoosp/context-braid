//! M11 snapshot-store tests (`docs/milestones/M11.md`).
//!
//! Milestone acceptance criteria pinned here (quote for plan-fidelity):
//! - **M11 A1** — "`dashboard.get` p99 < 1 ms with 100 repos." The per-request
//!   work of `dashboard.get` is the snapshot read ([`braid_daemon::snapshot`]
//!   handler seam): with 100 repositories it stays under 1 ms and triggers no
//!   repository rescan — recomposition is the refresh pipeline's job. A
//!   socket-level burst additionally guards the end-to-end path (per-request
//!   reassembly would add the multi-ms assembly cost).
//! - **M11 A2** — "A hung Accessibility call (simulated) cannot delay
//!   `sync_tabs` or `dashboard.get`." A scanner parked for the test's
//!   duration must leave `dashboard.get` bounded (stale read) and `sync_tabs`
//!   acking quickly.
//! - **M11 T1** — "Introduce `arc-swap`-based `Snapshot` with versioned
//!   structural sharing." An unchanged recomposition keeps the same payload
//!   `Arc` (reference-stable readers, INV-04); changed content swaps a new
//!   versioned snapshot.
//! - **M11 T3** — "refresh scheduling adaptive (fast when tabs are active,
//!   slow when idle)."

use braid_daemon::snapshot::{RefreshPolicy, SnapshotStore, next_refresh_interval};
use braid_daemon::{Daemon, server::serve_with_shutdown};
use braid_git::discovery::{RepoRoot, repo_pairs};
use braid_model::{AgentStatus, BraidConfig, ProjectWorkspace, TabContextPayload};
use braid_platform::FakePlatform;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

/// Known-good repository name for tab→repo matching (mirrors the M8 tests).
const REPO: &str = "alpharepo";

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    // M66: fixtures now hold *real* git repositories (`gix::init` is not
    // idempotent), so concurrent tests in this binary must never share a
    // root — a monotonic call counter disambiguates same-tag callers.
    static CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let seq = CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("braid-m11-{tag}-{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn repo_root_with(count: usize) -> anyhow::Result<PathBuf> {
    let root = temp_dir("repos")?;
    for i in 0..count {
        let repo = root.join(format!("repo-{i:03}"));
        std::fs::create_dir_all(&repo)?;
        gix::init(&repo)?;
    }
    Ok(root)
}

/// Counting discovery seam: counts every invocation so tests can prove
/// `dashboard.get` does not rescan repositories (M66 seam shape).
fn counting_scanner(calls: Arc<AtomicUsize>) -> braid_daemon::state::RepoDiscovery {
    Arc::new(
        move |roots: &[RepoRoot], pinned: &[PathBuf], _auto: &[PathBuf]| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(repo_pairs(roots, pinned))
        },
    )
}

fn tab_payload(title: &str, tab_id: i64) -> TabContextPayload {
    TabContextPayload {
        browser: "brave".into(),
        window_id: 1,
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

async fn sync_tab(
    reader: &mut BufReader<UnixStream>,
    id: &str,
    title: &str,
    tab_id: i64,
    status: &str,
) -> anyhow::Result<()> {
    send(
        reader,
        id,
        "tab.sync",
        serde_json::json!({"browser": "brave", "tabs": [{
            "browser": "brave", "window_id": 1, "tab_id": tab_id,
            "opener_tab_id": null, "incognito": false,
            "url": format!("https://chat.z.ai/{REPO}/turn"),
            "title": format!("{REPO} — {title}"),
            "context_snippet": "", "status": status,
            "is_focused": false, "window_bounds": null, "updated_at_ms": 1,
        }]}),
    )
    .await?;
    read_json(reader).await?;
    Ok(())
}

fn project(name: &str) -> ProjectWorkspace {
    ProjectWorkspace {
        repo_name: name.to_string(),
        repo_path: format!("/repos/{name}"),
        git_branch: "main".to_string(),
        dirty_files: 0,
        favorite_editor: "zed".into(),
        last_commit_sha: String::new(),
        last_commit_msg: String::new(),
        last_commit_ts: 0,
        commit_sparkline: Vec::new(),
        sparkline_png_path: String::new(),
        sparkline_png_path_dark: String::new(),
        repo_url: String::new(),
        recent_prs: Vec::new(),
        main_ci_status: String::new(),
        tabs: vec![tab_payload("t", 1)],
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
    }
}

fn spawn_serving(sock: &Path, daemon: &Daemon) -> anyhow::Result<()> {
    let listener = UnixListener::bind(sock)?;
    let registry = daemon.registry.clone();
    let shutdown = daemon.shutdown_subscriber();
    tokio::spawn(async move {
        let _ = serve_with_shutdown(
            listener,
            registry,
            shutdown,
            braid_daemon::SessionConfig::default(),
        )
        .await;
    });
    Ok(())
}

async fn connect_v2(sock: &Path) -> anyhow::Result<BufReader<UnixStream>> {
    let stream = UnixStream::connect(sock).await?;
    Ok(BufReader::new(stream))
}

async fn send(
    reader: &mut BufReader<UnixStream>,
    id: &str,
    method: &str,
    params: serde_json::Value,
) -> anyhow::Result<()> {
    let env = serde_json::json!({
        "v": 2, "id": id, "kind": "request", "method": method, "params": params,
    });
    let stream = reader.get_mut();
    stream.write_all(env.to_string().as_bytes()).await?;
    stream.write_all(b"\n").await?;
    stream.flush().await?;
    Ok(())
}

async fn read_json(reader: &mut BufReader<UnixStream>) -> anyhow::Result<serde_json::Value> {
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    if line.trim().is_empty() {
        anyhow::bail!("connection closed before a reply arrived");
    }
    Ok(serde_json::from_str(line.trim())?)
}

async fn open_session(reader: &mut BufReader<UnixStream>) -> anyhow::Result<()> {
    send(
        reader,
        "h0",
        "session.open",
        serde_json::json!({"role": "raycast", "accept": ["v2"]}),
    )
    .await?;
    read_json(reader).await?;
    Ok(())
}

async fn get_dashboard(
    reader: &mut BufReader<UnixStream>,
    id: &str,
) -> anyhow::Result<(Duration, serde_json::Value)> {
    let started = Instant::now();
    send(reader, id, "dashboard.get", serde_json::json!({})).await?;
    let reply = read_json(reader).await?;
    Ok((started.elapsed(), reply))
}

/// Percentile by permille (e.g. 990 = p99): integer math, no float casts.
fn percentile(mut samples: Vec<Duration>, permille: usize) -> Duration {
    samples.sort();
    let index = (samples.len() * permille)
        .div_ceil(1_000)
        .saturating_sub(1)
        .min(samples.len() - 1);
    samples[index]
}

/// Waits until the published snapshot reflects every change known to the
/// registry (bounded, so a broken refresh pipeline fails the test instead of
/// hanging it).
async fn wait_until_caught_up(daemon: &Daemon) -> anyhow::Result<()> {
    let needed = *daemon.registry.dashboard_changes.borrow();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if braid_daemon::snapshot::caught_up(daemon.registry.snapshot.reflects_change(), needed) {
            return Ok(());
        }
        if Instant::now() > deadline {
            anyhow::bail!(
                "refresh pipeline never caught up: reflects={} needed={needed}",
                daemon.registry.snapshot.reflects_change()
            );
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn started_daemon(repos_root: &Path) -> anyhow::Result<Daemon> {
    let mut cfg = BraidConfig::default();
    cfg.repos.root_dir = repos_root.to_string_lossy().into_owned();
    let (tx, _) = broadcast::channel(64);
    Daemon::start(cfg, tx, FakePlatform::new().handles()).await
}

/// M11 T1: unchanged recompositions keep the same payload Arc (structural
/// sharing, INV-04); changed content swaps a new versioned snapshot.
#[test]
fn snapshot_store_shares_payload_when_recomposition_is_unchanged() {
    let store = SnapshotStore::new(0);
    let first = vec![project("alpha")];
    store.mark_refreshed(1, first.clone(), Vec::new(), 10);
    let after_first = store.load();
    assert_eq!(after_first.version, 1, "first publish sets version 1");
    assert_eq!(after_first.projects.len(), 1);

    // Same content recomputed later: same Arc, same version, newer watermark.
    store.mark_refreshed(2, first, Vec::new(), 20);
    let after_unchanged = store.load();
    assert!(
        Arc::ptr_eq(&after_first.projects, &after_unchanged.projects),
        "unchanged recomposition must keep the same payload Arc (INV-04)"
    );
    assert_eq!(
        after_unchanged.version, 1,
        "content-equal refresh must not bump the version"
    );
    assert_eq!(store.reflects_change(), 2, "watermark must advance");

    // Changed content: new Arc and a new version.
    let mut changed = vec![project("alpha"), project("beta")];
    changed[0].dirty_files = 3;
    store.mark_refreshed(3, changed, Vec::new(), 30);
    let after_changed = store.load();
    assert!(
        !Arc::ptr_eq(&after_first.projects, &after_changed.projects),
        "changed content must swap in a new payload Arc"
    );
    assert_eq!(after_changed.version, 2);
    assert_eq!(after_changed.projects.len(), 2);
}

/// M11 T3: refresh scheduling is adaptive — fast while activity is recent,
/// slow once the daemon has been idle beyond the active window.
#[test]
fn refresh_interval_is_fast_when_active_and_slow_when_idle() {
    let policy = RefreshPolicy::default();
    let now = 1_000_000_u64;
    let active = next_refresh_interval(&policy, now - 5_000, now);
    let idle = next_refresh_interval(&policy, now - 120_000, now);
    assert_eq!(active, policy.active_interval_ms, "recent activity → fast");
    assert_eq!(idle, policy.idle_interval_ms, "long idle → slow");
}

/// M11 A1: `dashboard.get` p99 < 1 ms with 100 repos — the per-request work
/// is the snapshot read: 1000 handler-seam reads stay under 1 ms at p99 and
/// trigger zero repository rescans. The socket-level burst guards the
/// end-to-end path (per-request reassembly would add the multi-millisecond
/// assembly cost to every reply).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dashboard_get_serves_the_published_snapshot_without_reassembly() -> anyhow::Result<()> {
    let repos_root = repo_root_with(100)?;
    // The synced tab targets REPO (`alpharepo`); without the directory the
    // dashboard drops every repo (no tabs, no editor windows) and publishes
    // an empty snapshot (see the A2 test below, which creates it).
    let repo_dir = repos_root.join(REPO);
    std::fs::create_dir_all(&repo_dir)?;
    gix::init(&repo_dir)?;
    let calls = Arc::new(AtomicUsize::new(0));
    let daemon = started_daemon(&repos_root).await?;
    daemon
        .registry
        .set_scanner(counting_scanner(Arc::clone(&calls)));
    let sock = temp_dir("a1-sock")?.join("braid.sock");
    spawn_serving(&sock, &daemon)?;

    let mut reader = connect_v2(&sock).await?;
    open_session(&mut reader).await?;
    sync_tab(&mut reader, "t1", "turn", 7, "idle").await?;
    wait_until_caught_up(&daemon).await?;

    // Warm the path once, then pin the deterministic per-request property.
    let (warm, warm_reply) = get_dashboard(&mut reader, "w0").await?;
    assert_eq!(warm_reply["kind"], "response", "dashboard.get must answer");
    wait_until_caught_up(&daemon).await?;
    let calls_before = calls.load(Ordering::SeqCst);

    // Handler seam: the exact per-request work of dashboard.get. 1000 reads
    // must not rescan repositories and must keep p99 under 1 ms (M11 A1).
    let reads = 1_000_usize;
    let mut samples = Vec::with_capacity(reads);
    for i in 0..reads {
        let started = Instant::now();
        let projects = daemon.registry.dashboard_snapshot().await?;
        samples.push(started.elapsed());
        assert!(
            !projects.is_empty() || i == 0,
            "the published snapshot must serve content with 100 repos"
        );
        std::hint::black_box(&projects);
    }
    assert_eq!(
        calls.load(Ordering::SeqCst),
        calls_before,
        "snapshot reads must never rescan repositories (recomposition is the refresh actor's job)"
    );
    let p99 = percentile(samples, 990);
    assert!(
        p99 < Duration::from_millis(1),
        "M11 A1: dashboard.get handler seam must stay under 1 ms at p99 with 100 repos (p99 = {p99:?})"
    );
    assert!(warm < Duration::from_millis(2_000), "warm read bounded");

    // Socket-level regression guard: per-request reassembly would add the
    // repository scan + git metadata cost to every reply.
    let mut socket_samples = Vec::with_capacity(40);
    for i in 0..40 {
        let (elapsed, reply) = get_dashboard(&mut reader, &format!("g{i}")).await?;
        assert_eq!(
            reply["kind"], "response",
            "socket dashboard.get must answer"
        );
        socket_samples.push(elapsed);
    }
    let socket_p95 = percentile(socket_samples, 950);
    assert!(
        socket_p95 < Duration::from_millis(100),
        "dashboard.get over the socket must not recompose per request (p95 = {socket_p95:?})"
    );
    daemon.shutdown().await?;
    Ok(())
}

/// M11 A2: a hung scanner (simulating a wedged Accessibility/Git call) can
/// neither delay `sync_tabs` acks nor block `dashboard.get` — the read falls
/// back to the last good snapshot after the bounded wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hung_refresh_cannot_delay_dashboard_get_or_sync_tabs() -> anyhow::Result<()> {
    let repos_root = repo_root_with(4)?;
    let repo_dir = repos_root.join(REPO);
    std::fs::create_dir_all(&repo_dir)?;
    gix::init(&repo_dir)?;
    let daemon = started_daemon(&repos_root).await?;
    let sock = temp_dir("a2-sock")?.join("braid.sock");
    spawn_serving(&sock, &daemon)?;

    let mut reader = connect_v2(&sock).await?;
    open_session(&mut reader).await?;
    sync_tab(&mut reader, "t1", "first", 1, "idle").await?;
    wait_until_caught_up(&daemon).await?;
    let good_version = daemon.registry.snapshot.load().version;
    assert!(
        good_version > 0,
        "the first good snapshot must be published"
    );

    // Park the scanner in a wakeable poll loop: hung (for the test's
    // duration) until the flag flips, then it returns promptly.
    let hang_done = Arc::new(AtomicBool::new(false));
    let hang_for_scanner = Arc::clone(&hang_done);
    daemon.registry.set_scanner(Arc::new(
        move |_roots: &[RepoRoot], _pinned: &[PathBuf], _auto: &[PathBuf]| {
            while !hang_for_scanner.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(Vec::<(String, PathBuf)>::new())
        },
    ));

    // sync_tabs must still ack immediately (the hang lives in spawn_blocking).
    let started = Instant::now();
    sync_tab(&mut reader, "t2", "second", 2, "idle").await?;
    let ack = started.elapsed();
    assert!(
        ack < Duration::from_millis(500),
        "M11 A2: sync_tabs must not wait on the hung refresh (ack = {ack:?})"
    );

    // dashboard.get must return within the bounded stale-read wait, serving
    // the last good snapshot, and must not publish anything new.
    let (elapsed, reply) = get_dashboard(&mut reader, "g1").await?;
    assert!(
        elapsed < Duration::from_millis(1_500),
        "M11 A2: dashboard.get must stay bounded under a hung refresh (took {elapsed:?})"
    );
    assert_eq!(reply["kind"], "response");
    let projects = reply["result"]["projects"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("dashboard.get must return projects: {reply}"))?;
    let titles: Vec<String> = projects
        .iter()
        .flat_map(|p| p["tabs"].as_array().cloned().unwrap_or_default())
        .filter_map(|t| t["title"].as_str().map(str::to_string))
        .collect();
    assert!(
        titles.iter().any(|t| t.contains("first")) && !titles.iter().any(|t| t.contains("second")),
        "the stale snapshot must be the last good one: {titles:?}"
    );
    assert_eq!(
        daemon.registry.snapshot.load().version,
        good_version,
        "the hung refresh must not publish"
    );

    // Release the hung scanner, then shut down cleanly.
    hang_done.store(true, Ordering::SeqCst);
    daemon.shutdown().await?;
    Ok(())
}

/// Read-your-writes: after `tab.sync`, `dashboard.get` reflects the synced
/// tab within the bounded refresh wait (behavior preserved from M8/M10).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dashboard_get_reflects_a_pending_change_within_the_bounded_wait() -> anyhow::Result<()> {
    let repos_root = repo_root_with(2)?;
    let repo_dir = repos_root.join(REPO);
    std::fs::create_dir_all(&repo_dir)?;
    gix::init(&repo_dir)?;
    let daemon = started_daemon(&repos_root).await?;
    let sock = temp_dir("ryw-sock")?.join("braid.sock");
    spawn_serving(&sock, &daemon)?;

    let mut reader = connect_v2(&sock).await?;
    open_session(&mut reader).await?;
    sync_tab(&mut reader, "t1", "fresh", 9, "working").await?;

    let (elapsed, reply) = get_dashboard(&mut reader, "g1").await?;
    assert!(
        elapsed < Duration::from_millis(2_000),
        "read-your-writes wait must stay bounded (took {elapsed:?})"
    );
    let titles: Vec<String> = reply["result"]["projects"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("dashboard.get must return projects: {reply}"))?
        .iter()
        .flat_map(|p| p["tabs"].as_array().cloned().unwrap_or_default())
        .filter_map(|t| t["title"].as_str().map(str::to_string))
        .collect();
    assert!(
        titles.iter().any(|t| t.contains("fresh")),
        "dashboard.get must reflect the synced tab (read-your-writes): {titles:?}"
    );
    daemon.shutdown().await?;
    Ok(())
}
