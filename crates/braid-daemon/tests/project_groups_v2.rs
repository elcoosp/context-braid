//! M71 (`docs/milestones/M71.md`) — the workspace-groups daemon seam: the
//! project mute cascade (A1), the deterministic ordering/grouping (A2),
//! the durable persistence (T4) and the v2 protocol methods.
//!
//! Acceptance criteria pinned here, quoting `docs/milestones/M71.md`:
//! > **A1.** Muting a project mutes all its repos; filters in Raycast/app
//! > work per project.
//! > **A2.** Project membership affects ordering and grouping
//! > deterministically (snapshot tests).

use braid_daemon::Daemon;
use braid_daemon::state::{DaemonState, DashboardInputs, RepoDiscovery};
use braid_model::projects::{ProjectDirectory, ProjectGroup};
use braid_model::{BraidConfig, ProjectWorkspace, TabContextPayload};
use braid_platform::FakePlatform;
use braid_store::{BraidStore, InMemoryStore, WriteOp};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::broadcast;

fn group(name: &str, repos: &[&str]) -> ProjectGroup {
    ProjectGroup::new(
        name,
        repos.iter().copied().map(String::from).collect(),
        \"\",
        "",
        Vec::new(),
        false,
        0,
    )
    .expect("valid group")
}

fn workspace(repo_name: &str, has_alert: bool) -> ProjectWorkspace {
    ProjectWorkspace {
        repo_name: repo_name.to_string(),
        repo_path: format!("/code/{repo_name}"),
        git_branch: String::new(),
        dirty_files: 0,
        favorite_editor: String::new(),
        last_commit_sha: String::new(),
        last_commit_msg: String::new(),
        last_commit_ts: 0,
        commit_sparkline: Vec::new(),
        sparkline_png_path: String::new(),
        repo_url: String::new(),
        recent_prs: Vec::new(),
        main_ci_status: String::new(),
        tabs: Vec::new(),
        has_alert,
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
    }
}

fn fake_discovery(repos: &[&str]) -> RepoDiscovery {
    let pairs: Vec<(String, PathBuf)> = repos
        .iter()
        .map(|name| ((*name).to_string(), PathBuf::from(format!("/code/{name}"))))
        .collect();
    Arc::new(move |_roots, _pinned| Ok(pairs.clone()))
}

fn tab_for(repo: &str) -> TabContextPayload {
    TabContextPayload {
        browser: "brave".into(),
        window_id: 1,
        tab_id: repo
            .bytes()
            .fold(0u64, |acc, b| (acc + u64::from(b)) % 900)
            .min(i64::MAX as u64) as i64,
        opener_tab_id: None,
        incognito: false,
        url: format!("file:///code/{repo}"),
        title: format!("working on {repo}"),
        context_snippet: String::new(),
        status: braid_model::AgentStatus::Idle,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 0,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
    }
}

fn dashboard_inputs(
    state: &mut DaemonState,
    repos: &[&str],
    tabs: Vec<TabContextPayload>,
) -> DashboardInputs {
    let mut inputs = state.dashboard_inputs();
    inputs.discovery = fake_discovery(repos);
    let mut tabs = tabs;
    tabs.extend(repos.iter().map(|repo| tab_for(repo)));
    inputs.tabs = tabs;
    inputs
}

/// M71 A1 — "Muting a project mutes all its repos": the project mute arm
/// arms (or clears, `duration_ms == 0`) the window for every member repo
/// in one call, returns the per-repo windows and emits the durable mirror
/// ops the existing M13 mute persistence executes.
#[test]
fn project_mute_cascades_to_all_member_repos() {
    let (push_tx, _) = broadcast::channel(8);
    let fake = FakePlatform::new();
    fake.clock.set_millis(1_000_000);
    let mut st = DaemonState::new(BraidConfig::default(), push_tx, fake.handles());
    st.project_directory
        .upsert(group("platform", &["web", "api", "cli"]))
        .expect("upsert");

    let (muted, ops) =
        braid_daemon::commands::handle_project_mute(&mut st, "platform", 30 * 60 * 1000)
            .expect("the cascade mutes every member");
    let mut repos: Vec<&str> = muted.iter().map(|row| row.repo.as_str()).collect();
    repos.sort_unstable();
    assert_eq!(repos, vec!["api", "cli", "web"], "every member is muted");
    assert!(
        muted.iter().all(|row| row.muted_until_ms > 1_000_000),
        "each member carries an armed window"
    );
    assert_eq!(ops.len(), 3, "one durable SetMute op per member");
    assert!(
        ops.iter().all(|op| matches!(op, WriteOp::SetMute { .. })),
        "the cascade reuses the M13 mute persistence: {ops:?}"
    );
    for repo in ["web", "api", "cli"] {
        assert!(
            st.muted_until_ms.contains_key(repo),
            "{repo} is muted in the live state"
        );
    }

    // Clearing (`duration_ms == 0`) lifts every member's window at once.
    let (muted, ops) =
        braid_daemon::commands::handle_project_mute(&mut st, "platform", 0).expect("clear");
    assert!(muted.iter().all(|row| row.muted_until_ms == 0), "cleared");
    assert!(
        ops.iter().all(|op| matches!(op, WriteOp::ClearMute { .. })),
        "clears ride the same persistence"
    );
    assert!(st.muted_until_ms.is_empty(), "no member stays muted");

    // An unknown project is a coded params rejection, not a silent no-op.
    let outcome = braid_daemon::commands::handle_project_mute(&mut st, "missing", 1_000);
    assert!(outcome.is_err(), "unknown projects are rejected");
}

/// M71 A2 — "Project membership affects ordering and grouping
/// deterministically (snapshot tests)": favorites pin to the top of their
/// alert band, same-project workspaces sort adjacently under the project
/// name, ungrouped repos keep the repo-name slot, and the composition is
/// a pure function of the inputs (pinned snapshot).
#[test]
fn project_membership_orders_and_groups_deterministically() {
    let (push_tx, _) = broadcast::channel(8);
    let fake = FakePlatform::new();
    let mut st = DaemonState::new(BraidConfig::default(), push_tx, fake.handles());
    st.project_directory
        .upsert(group("platform", &["cli", "web"]))
        .expect("upsert");
    st.project_directory
        .upsert({
            let mut favorite = group("infra", &["ops"]);
            favorite.favorite = true;
            favorite
        })
        .expect("upsert");

    let inputs = dashboard_inputs(&mut st, &["zzz", "web", "ops", "cli", "aaa"], Vec::new());
    let (projects, learned) = braid_daemon::state::assemble_dashboard(inputs).expect("assembly");
    assert_eq!(learned.len(), 5, "every repo tab learned its match");
    let names: Vec<&str> = projects.iter().map(|p| p.repo_name.as_str()).collect();
    assert_eq!(
        names,
        vec!["ops", "aaa", "cli", "web", "zzz"],
        "favorite project first, project siblings adjacent under their group \
         name, ungrouped repos by name: {names:?}"
    );
    let project_of = |name: &str| {
        projects
            .iter()
            .find(|p| p.repo_name == name)
            .and_then(|p| p.project.as_ref())
            .map(|reference| reference.name.clone())
    };
    assert_eq!(project_of("cli").as_deref(), Some("platform"));
    assert_eq!(project_of("web").as_deref(), Some("platform"));
    assert_eq!(project_of("ops").as_deref(), Some("infra"));
    assert_eq!(project_of("aaa"), None, "ungrouped repos carry no project");

    // Snapshot: the full ordered payload is pinned, so any ordering or
    // grouping drift fails the review diff (A2 snapshot test).
    let snapshot: Vec<(&str, Option<String>)> = projects
        .iter()
        .map(|p| {
            (
                p.repo_name.as_str(),
                p.project.as_ref().map(|r| r.name.clone()),
            )
        })
        .collect();
    insta::assert_json_snapshot!("m71_project_ordering", snapshot);

    // Determinism: identical inputs, identical output.
    let inputs = dashboard_inputs(&mut st, &["zzz", "web", "ops", "cli", "aaa"], Vec::new());
    let (again, _) = braid_daemon::state::assemble_dashboard(inputs).expect("assembly");
    let again_names: Vec<&str> = again.iter().map(|p| p.repo_name.as_str()).collect();
    assert_eq!(
        again_names,
        vec!["ops", "aaa", "cli", "web", "zzz"],
        "assembly is a pure function of its inputs"
    );
}

/// M71 T4 — "Persist and sync via the store": the directory rehydrates from
/// the store mirror on daemon start, and project mutations emit the mirror
/// ops that persist them.
#[tokio::test]
async fn project_directory_rehydrates_from_the_store() -> anyhow::Result<()> {
    let store: Arc<dyn BraidStore> = Arc::new(InMemoryStore::new());
    let (push_tx, _) = broadcast::channel(8);
    let fake = FakePlatform::new();
    fake.clock.set_millis(2_000);
    let daemon = Daemon::start_with_store(
        BraidConfig::default(),
        push_tx,
        fake.handles(),
        Arc::clone(&store),
    )
    .await?;

    daemon
        .registry
        .set_project(group("platform", &["web", "api"]))
        .await
        .expect("project.set persists");
    daemon.registry.flush_store().await?;
    daemon.shutdown().await?;

    // A fresh daemon over the same store rehydrates the group.
    let (push_tx, _) = broadcast::channel(8);
    let fake = FakePlatform::new();
    let daemon = Daemon::start_with_store(
        BraidConfig::default(),
        push_tx,
        fake.handles(),
        Arc::clone(&store),
    )
    .await?;
    let groups = daemon.registry.list_projects().await?;
    assert_eq!(
        groups.len(),
        1,
        "the group survives the restart: {groups:?}"
    );
    assert_eq!(groups[0].name, "platform");
    assert_eq!(groups[0].repos, vec!["api".to_string(), "web".to_string()]);

    daemon
        .registry
        .remove_project("platform")
        .await
        .expect("project.remove");
    daemon.registry.flush_store().await?;
    assert!(
        daemon.registry.list_projects().await?.is_empty(),
        "the removal is live"
    );
    daemon.shutdown().await?;
    Ok(())
}

/// M71 T2/T4 — the v2 protocol methods (`project.set`, `project.list`,
/// `project.remove`, `project.mute`) conform to the catalogue: handshake,
/// typed results and the scope gate, over a real socket (the M66
/// conformance harness shape).
#[tokio::test]
async fn project_methods_serve_over_protocol_v2() -> anyhow::Result<()> {
    use serde_json::{Value, json};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{UnixListener, UnixStream};

    async fn send_json(reader: &mut BufReader<UnixStream>, envelope: Value) -> anyhow::Result<()> {
        reader
            .get_mut()
            .write_all(envelope.to_string().as_bytes())
            .await?;
        reader.get_mut().write_all(b"\n").await?;
        reader.get_mut().flush().await?;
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

    async fn ask(
        reader: &mut BufReader<UnixStream>,
        id: &str,
        method: &str,
        params: Value,
    ) -> anyhow::Result<Value> {
        send_json(
            reader,
            json!({"v": 2, "id": id, "kind": "request", "method": method, "params": params}),
        )
        .await?;
        read_json(reader).await
    }

    let (push_tx, _) = broadcast::channel(8);
    let daemon = Daemon::start(
        BraidConfig::default(),
        push_tx,
        FakePlatform::new().handles(),
    )
    .await?;
    let registry = daemon.registry.clone();
    registry
        .set_project(group("platform", &["web"]))
        .await
        .expect("seed one group");

    let dir = std::env::temp_dir().join(format!("braid-m71-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let sock = dir.join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    let _server = tokio::spawn(async move {
        let _ = braid_daemon::server::serve(listener, registry).await;
    });

    let mut reader = BufReader::new(UnixStream::connect(&sock).await?);
    send_json(
        &mut reader,
        json!({
            "v": 2, "id": "h0", "kind": "request", "method": "session.open",
            "params": {"role": "raycast", "accept": ["v2"]}
        }),
    )
    .await?;
    let handshake = read_json(&mut reader).await?;
    assert_eq!(handshake["kind"], "response", "handshake: {handshake}");

    let reply = ask(&mut reader, "p1", "project.list", json!({})).await?;
    let groups = reply["result"]["groups"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("project.list failed: {reply}"))?;
    assert_eq!(groups.len(), 1, "the seeded group is served: {reply}");
    assert_eq!(groups[0]["name"], "platform");

    let reply = ask(
        &mut reader,
        "p2",
        "project.mute",
        json!({"name": "platform", "duration_ms": 1_800_000}),
    )
    .await?;
    let muted = reply["result"]["muted"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("project.mute failed: {reply}"))?;
    assert_eq!(muted.len(), 1, "the cascade reports one member: {reply}");
    assert!(muted[0]["muted_until_ms"].as_u64().unwrap_or(0) > 0);

    // The extension role is denied the project mutations (M9 T3 matrix).
    let mut second = BufReader::new(UnixStream::connect(&sock).await?);
    send_json(
        &mut second,
        json!({
            "v": 2, "id": "h1", "kind": "request", "method": "session.open",
            "params": {"role": "extension", "accept": ["v2"]}
        }),
    )
    .await?;
    let _ = read_json(&mut second).await?;
    let reply = ask(
        &mut second,
        "p3",
        "project.remove",
        json!({"name": "platform"}),
    )
    .await?;
    assert_eq!(
        reply["kind"], "error",
        "the extension cannot mutate projects: {reply}"
    );

    let reply = ask(
        &mut reader,
        "p4",
        "project.remove",
        json!({"name": "platform"}),
    )
    .await?;
    assert_eq!(
        reply["result"]["removed"], true,
        "the owner removes: {reply}"
    );
    daemon.shutdown().await?;
    Ok(())
}
