//! M68 (`docs/milestones/M68.md`) — worktrees as first-class workspaces: the
//! dashboard workspace relation (A1) and the `worktree.*` protocol v2
//! methods (T1/T4 wire-up).
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//! - **M68 A1** — "Two agents in two worktrees of one repo appear as two
//!   workspaces with separate alerts and actions." (`two_worktrees_*`)
//! - **M68 T4** — "Safety: refuse deleting dirty worktrees; show
//!   confirmations." (the `E4002` refusal over the wire + confirm flag)
//! - **M68 T1** — list/create/prune/open surface as user actions on the v2
//!   router, scoped like the other `repo.*` verbs (M9 T3 matrix).
//!
//! Harness mirrors `repo_catalogue_v2.rs` (M66) — same conventions.

use braid_daemon::{Daemon, RegistryHandle, SessionConfig, server::serve_with_session_config};
use braid_model::BraidConfig;
use braid_model::TabContextPayload;
use braid_model::domain::{AgentStatus, ProjectWorkspace};
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m68-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

async fn state_with() -> anyhow::Result<RegistryHandle> {
    let (tx, _) = broadcast::channel(16);
    Ok(
        Daemon::start(BraidConfig::default(), tx, FakePlatform::new().handles())
            .await?
            .registry,
    )
}

fn spawn_server(tag: &str, registry: RegistryHandle) -> anyhow::Result<PathBuf> {
    let sock = temp_dir(tag)?.join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    tokio::spawn(async move {
        let _ = serve_with_session_config(listener, registry, SessionConfig::default()).await;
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

async fn handshake(reader: &mut BufReader<UnixStream>, role: &str) -> anyhow::Result<Value> {
    send_json(
        reader,
        &json!({
            "v": 2, "id": "h0", "kind": "request", "method": "session.open",
            "params": {"role": role, "accept": ["v2"]}
        }),
    )
    .await?;
    let reply = read_json(reader).await?;
    assert_eq!(reply["kind"], "response", "handshake must respond: {reply}");
    Ok(reply["result"].clone())
}

/// A committed repository (workspace git-CLI fixture convention).
fn init_repo(dir: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("seed.txt"), "seed\n")?;
    let steps: [&[&str]; 5] = [
        &["init", "-b", "main"],
        &["config", "user.email", "ci@contextbraid.dev"],
        &["config", "user.name", "CI"],
        &["add", "."],
        &["commit", "-m", "feat: seed"],
    ];
    for args in steps {
        let out = Command::new("git").args(args).current_dir(dir).output()?;
        anyhow::ensure!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(())
}

/// Builds the dashboard inputs the same way the actor does (M66 T1 seam):
/// production discovery over the config roots, fake platform handles.
fn dashboard_inputs(
    roots_dir: &Path,
    tabs: Vec<TabContextPayload>,
) -> braid_daemon::state::DashboardInputs {
    let mut config = BraidConfig::default();
    config.repos.root_dir = roots_dir.to_string_lossy().into_owned();
    braid_daemon::state::DashboardInputs {
        project_directory: braid_model::projects::ProjectDirectory::new(),
        corrections: braid_model::corrections::CorrectionLayer::new(),
        learned_aliases: braid_model::corrections::LearnedAliases::new(),
        match_embeddings: std::sync::Arc::new(
            braid_daemon::match_embedding::MatchEmbeddingIndex::new(),
        ),
        // M182: tests/benches keep the pre-M182 behaviour (no detection input).
        ci_loop: None,
        repos_root: roots_dir.to_path_buf(),
        roots: braid_daemon::catalogue::config_roots(&config),
        pinned: Vec::new(),
        tabs,
        history: std::collections::HashMap::new(),

        recency: braid_model::RepoRecency::default(),
        editor_favorite: String::new(),
        muted_until_ms: std::collections::HashMap::new(),
        receipts_last_visit: std::collections::HashMap::new(),
        now_millis: 0,
        platform: FakePlatform::new().handles(),
        discovery: Arc::new(braid_daemon::catalogue::discover_pairs),
        auto: None,
        config,
    }
}

fn tab(browser: &str, id: i64, url: &str, title: &str, status: AgentStatus) -> TabContextPayload {
    TabContextPayload {
        browser: browser.to_string(),
        window_id: 1,
        tab_id: id,
        opener_tab_id: None,
        incognito: false,
        url: url.to_string(),
        title: title.to_string(),
        context_snippet: String::new(),
        status,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 0,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

/// Finds one workspace by repo path.
fn workspace<'a>(projects: &'a [ProjectWorkspace], path: &Path) -> Option<&'a ProjectWorkspace> {
    // The dashboard reports canonical repository paths (`/private/tmp/...`
    // for a `/tmp/...` fixture on macOS).
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    projects
        .iter()
        .find(|p| Path::new(&p.repo_path) == canonical.as_path() || Path::new(&p.repo_path) == path)
}

/// M68 A1 — "Two agents in two worktrees of one repo appear as two
/// workspaces with separate alerts and actions."
///
/// The two worktrees live OUTSIDE the scanned root to prove the M68 merge:
/// worktrees of a discovered repository are listed even when their directory
/// is not under a configured root (T1 "relate them"). Each agent tab binds
/// to its own worktree through the branch/path signals (T2), so the alerts
/// stay separate.
#[tokio::test]
async fn two_worktrees_appear_as_two_workspaces_with_separate_alerts() -> anyhow::Result<()> {
    let root = temp_dir("a1")?;
    let scanned = root.join("scanned");
    let elsewhere = root.join("elsewhere");
    std::fs::create_dir_all(&scanned)?;
    let repo = scanned.join("oxide-core");
    init_repo(&repo)?;

    let one = braid_git::worktrees::create_worktree(&repo, "feat/one", Some(&elsewhere))?;
    let two = braid_git::worktrees::create_worktree(&repo, "feat/two", Some(&elsewhere))?;

    let tabs = vec![
        tab(
            "chrome",
            11,
            &format!("file://{}/src/main.rs", one.path.display()),
            "oxid agent — feat/one",
            AgentStatus::NeedsAttention,
        ),
        tab(
            "chrome",
            12,
            &format!("file://{}/src/lib.rs", two.path.display()),
            "oxid agent — feat/two",
            AgentStatus::Idle,
        ),
    ];

    let (projects, _learned) =
        braid_daemon::state::assemble_dashboard(dashboard_inputs(&scanned, tabs))?;

    let repo_path_text = repo
        .canonicalize()
        .unwrap_or_else(|_| repo.clone())
        .to_string_lossy()
        .into_owned();
    let ws_one = workspace(&projects, &one.path)
        .ok_or_else(|| anyhow::anyhow!("worktree one is its own workspace: {projects:?}"))?;
    let ws_two = workspace(&projects, &two.path)
        .ok_or_else(|| anyhow::anyhow!("worktree two is its own workspace: {projects:?}"))?;
    anyhow::ensure!(
        ws_one.worktree_of.as_deref() == Some(repo_path_text.as_str())
            && ws_two.worktree_of.as_deref() == Some(repo_path_text.as_str()),
        "both worktrees relate to the parent repo (A1 grouping data)"
    );
    anyhow::ensure!(
        ws_one.worktree_branch.as_deref() == Some("feat/one")
            && ws_two.worktree_branch.as_deref() == Some("feat/two"),
        "each workspace carries its own branch"
    );
    anyhow::ensure!(
        ws_one.has_alert && !ws_two.has_alert,
        "alerts are per-workspace (separate alerts, A1)"
    );
    anyhow::ensure!(
        ws_one.repo_name == "oxide-core-feat-one" && ws_two.repo_name == "oxide-core-feat-two",
        "the predictable <repo>-<branch> names are the workspace names (T1)"
    );
    Ok(())
}

/// M68 T1/T4 over the wire: `worktree.create` → `worktree.list` → dirty
/// `worktree.remove` refusal (`E4002`) → confirmed removal.
#[tokio::test]
async fn worktree_methods_round_trip_over_the_v2_router() -> anyhow::Result<()> {
    let root = temp_dir("v2")?;
    let repo = root.join("oxide-core");
    init_repo(&repo)?;

    let sock = spawn_server("wt-v2", state_with().await?)?;
    let mut reader = connect(&sock).await?;
    handshake(&mut reader, "raycast").await?;

    send_json(
        &mut reader,
        &json!({
            "v": 2, "id": "w1", "kind": "request", "method": "worktree.create",
            "params": {"repo_path": repo.to_string_lossy(), "branch": "feat/one"}
        }),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    let result = reply
        .get("result")
        .ok_or_else(|| anyhow::anyhow!("worktree.create failed: {reply}"))?;
    anyhow::ensure!(
        result["worktree"]["branch"] == "feat/one" && result["worktree"]["is_main"] == false,
        "the created worktree entry reports its branch: {reply}"
    );
    let created_path = result["worktree"]["path"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("create reports the worktree path: {reply}"))?
        .to_string();

    send_json(
        &mut reader,
        &json!({
            "v": 2, "id": "w2", "kind": "request", "method": "worktree.list",
            "params": {"repo_path": repo.to_string_lossy()}
        }),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    let entries = reply["result"]["worktrees"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("worktree.list failed: {reply}"))?;
    anyhow::ensure!(entries.len() == 2, "main + created are listed: {reply}");

    // Make the worktree dirty, then refuse the unconfirmed removal (T4).
    std::fs::write(
        Path::new(&created_path).join("agent.patch"),
        "uncommitted work",
    )?;
    send_json(
        &mut reader,
        &json!({
            "v": 2, "id": "w3", "kind": "request", "method": "worktree.remove",
            "params": {"worktree_path": created_path, "confirm_dirty": false}
        }),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    anyhow::ensure!(
        reply["error"]["code"] == 4002,
        "the dirty refusal is E4002 over the wire: {reply}"
    );

    send_json(
        &mut reader,
        &json!({
            "v": 2, "id": "w4", "kind": "request", "method": "worktree.remove",
            "params": {"worktree_path": created_path, "confirm_dirty": true}
        }),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    anyhow::ensure!(
        reply["result"]["removed"] == true,
        "the confirmed removal succeeds: {reply}"
    );
    anyhow::ensure!(
        !Path::new(&created_path).exists(),
        "the worktree directory is gone (round-trip)"
    );
    Ok(())
}

/// M68 T1: stale-metadata prune is a user action on the router; a vanished
/// worktree directory is cleaned (`A2` round-trip safety).
#[tokio::test]
async fn worktree_prune_cleans_vanished_entries() -> anyhow::Result<()> {
    let root = temp_dir("prune")?;
    let repo = root.join("oxide-core");
    init_repo(&repo)?;

    let sock = spawn_server("wt-prune", state_with().await?)?;
    let mut reader = connect(&sock).await?;
    handshake(&mut reader, "raycast").await?;
    send_json(
        &mut reader,
        &json!({
            "v": 2, "id": "p1", "kind": "request", "method": "worktree.create",
            "params": {"repo_path": repo.to_string_lossy(), "branch": "feat/gone"}
        }),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    let created = reply["result"]["worktree"]["path"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("create failed: {reply}"))?
        .to_string();
    std::fs::remove_dir_all(&created)?;

    send_json(
        &mut reader,
        &json!({
            "v": 2, "id": "p2", "kind": "request", "method": "worktree.prune",
            "params": {"repo_path": repo.to_string_lossy()}
        }),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    anyhow::ensure!(
        reply["result"]["pruned"].as_u64().unwrap_or(0) >= 1,
        "the vanished entry is pruned: {reply}"
    );
    Ok(())
}

/// M68 T1: `worktree.open` opens a worktree like any repo target — the fake
/// platform records the editor launch (the A1 "actions" half).
#[tokio::test]
async fn worktree_open_targets_the_editor() -> anyhow::Result<()> {
    let root = temp_dir("open")?;
    let repo = root.join("oxide-core");
    init_repo(&repo)?;
    let created = braid_git::worktrees::create_worktree(&repo, "feat/one", None)?;

    let sock = spawn_server("wt-open", state_with().await?)?;
    let mut reader = connect(&sock).await?;
    handshake(&mut reader, "raycast").await?;
    // REQ-048: the open target must be a discovered repository — the
    // dashboard merge (or, here, the M66 pin) is what makes the worktree
    // known to the daemon.
    send_json(
        &mut reader,
        &json!({
            "v": 2, "id": "o0", "kind": "request", "method": "repo.add",
            "params": {"path": created.path.to_string_lossy()}
        }),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    anyhow::ensure!(reply.get("error").is_none(), "repo.add pins: {reply}");
    send_json(
        &mut reader,
        &json!({
            "v": 2, "id": "o1", "kind": "request", "method": "worktree.open",
            "params": {"worktree_path": created.path.to_string_lossy(), "target": "editor"}
        }),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    anyhow::ensure!(
        reply.get("error").is_none(),
        "the editor open succeeds on the fake platform: {reply}"
    );
    Ok(())
}

/// M68 T1 + M9 T3: `worktree.list` is a read; the extension role holds only
/// `Sense`, so the mutation verbs are refused with `E2003`.
#[tokio::test]
async fn extension_role_cannot_mutate_worktrees() -> anyhow::Result<()> {
    let root = temp_dir("role")?;
    let repo = root.join("oxide-core");
    init_repo(&repo)?;
    let sock = spawn_server("wt-role", state_with().await?)?;
    let mut reader = connect(&sock).await?;
    handshake(&mut reader, "extension").await?;
    send_json(
        &mut reader,
        &json!({
            "v": 2, "id": "x1", "kind": "request", "method": "worktree.create",
            "params": {"repo_path": repo.to_string_lossy(), "branch": "feat/one"}
        }),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    anyhow::ensure!(reply["error"]["code"] == 2003, "role check: {reply}");
    Ok(())
}
