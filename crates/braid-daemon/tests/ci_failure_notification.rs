//! M75 T3 (`docs/milestones/M75.md`) — the branch-CI wire-up: the dashboard
//! payload carries the structured branch CI, and a fresh CI failure raises
//! exactly one repository-level notification (INV-14), silenced while the
//! repository is muted.
//!
//! Roadmap acceptance criteria pinned here (quoted from the plan):
//! - **M75 A2** — "Failing check names are available to rules and context
//!   packs (M145)." (the payload's `failing_checks` ride the dashboard.)
//! - **M75 T3** — "Show in dashboard data, menu bar badges and notifications
//!   ('CI failed on feature/x')."
//!
//! The forge worker's M75 cache is primed through a real
//! [`ForgeRefresher::refresh_branch_ci`] against a local HTTP mock, so the
//! test covers the full seam: check-runs document → `BranchCi` → cache →
//! dashboard payload + notification.

use braid_daemon::state::{DashboardInputs, assemble_dashboard};
use braid_git::forge::{Forge, ForgeRepoRef};
use braid_git::forge_github::{ForgeConfig, GithubForge};
use braid_git::forge_worker::ForgeRefresher;
use braid_platform::{AlertKind, FakePlatform};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// The responder signature: `(request path) -> full response bytes`.
type Responder = Arc<dyn Fn(&str) -> Vec<u8> + Send + Sync>;

/// A tiny deterministic HTTP/1.1 mock ( convention).
struct MockForge {
    addr: String,
    handle: tokio::task::JoinHandle<()>,
}

impl MockForge {
    async fn spawn(answer: Responder) -> anyhow::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?.to_string();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let answer = Arc::clone(&answer);
                tokio::spawn(async move {
                    let _ = serve_one(stream, answer).await;
                });
            }
        });
        Ok(Self { addr, handle })
    }

    fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn shutdown(self) {
        self.handle.abort();
    }
}

async fn serve_one(stream: TcpStream, answer: Responder) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    reader.read_line(&mut request_line).await?;
    let mut headers = String::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).await?;
        if line == "\r\n" || line.is_empty() {
            break;
        }
        headers.push_str(&line);
    }
    let _ = headers;
    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_string();
    let body = answer(&path);
    reader.get_mut().write_all(&body).await?;
    reader.get_mut().flush().await?;
    Ok(())
}

fn json_response(body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// Seeds a repository on `feature/x` with an upstream so the refresher
/// queries the branch's remote head (M75 T1).
fn seed_repo(root: &std::path::Path, name: &str) -> anyhow::Result<std::path::PathBuf> {
    let repo = root.join(name);
    std::fs::create_dir_all(&repo)?;
    std::fs::write(repo.join("seed.txt"), "seed\n")?;
    let steps: [&[&str]; 8] = [
        &["init", "-b", "main"],
        &["config", "user.email", "ci@contextbraid.dev"],
        &["config", "user.name", "CI"],
        &["add", "."],
        &["commit", "-m", "feat: seed"],
        &["checkout", "-b", "feature/x"],
        &["config", "branch.feature/x.remote", "origin"],
        &["config", "branch.feature/x.merge", "refs/heads/feature/x"],
    ];
    for args in steps {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .output()?;
        anyhow::ensure!(out.status.success(), "git {args:?} failed");
    }
    Ok(repo)
}

fn tab_for(repo_name: &str) -> braid_model::TabContextPayload {
    braid_model::TabContextPayload {
        browser: "chromium".to_string(),
        window_id: 1,
        tab_id: 7,
        opener_tab_id: None,
        incognito: false,
        url: format!("https://chat.example.com/c/{repo_name}"),
        title: format!("{repo_name} session chat"),
        context_snippet: String::new(),
        status: braid_model::AgentStatus::Working,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 1_000,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

fn inputs(
    platform: &FakePlatform,
    repo_root: &std::path::Path,
    repo_name: &str,
    muted: &[&str],
) -> DashboardInputs {
    let mut config = braid_model::BraidConfig::default();
    config.repos.root_dir = repo_root.to_string_lossy().into_owned();
    config.repos.ignore = Vec::new();
    let roots = braid_daemon::catalogue::config_roots(&config);
    let mut muted_until_ms = std::collections::HashMap::new();
    for name in muted {
        muted_until_ms.insert((*name).to_string(), u64::MAX);
    }
    DashboardInputs {
        project_directory: braid_model::projects::ProjectDirectory::new(),
        corrections: braid_model::corrections::CorrectionLayer::new(),
        learned_aliases: braid_model::corrections::LearnedAliases::new(),
        match_embeddings: std::sync::Arc::new(
            braid_daemon::match_embedding::MatchEmbeddingIndex::new(),
        ),
        // M182: these tests keep the pre-M182 behaviour (no detection input).
        ci_loop: None,
        config,
        repos_root: repo_root.to_path_buf(),
        tabs: vec![tab_for(repo_name)],
        history: std::collections::HashMap::new(),

        recency: braid_model::RepoRecency::default(),
        editor_favorite: "cursor".to_string(),
        muted_until_ms,
        receipts_last_visit: std::collections::HashMap::new(),
        now_millis: 1_700_000_000_000,
        platform: platform.handles(),
        roots,
        pinned: Vec::new(),
        discovery: Arc::new(braid_daemon::catalogue::discover_pairs),
        auto: None,
    }
}

#[tokio::test]
async fn ci_failure_notifies_once_and_rides_the_dashboard() -> anyhow::Result<()> {
    let root = std::env::temp_dir().join(format!(
        "braid-m75-t3-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos())
    ));
    let repo = seed_repo(&root, "ci-repo")?;
    let mock = MockForge::spawn(Arc::new(|path| {
        if path.contains("/check-runs") {
            let body = r#"{"head_sha":"abc1234def5678","check_runs":[
                {"name":"build","status":"completed","conclusion":"success","html_url":"https://ci/build"},
                {"name":"lint","status":"completed","conclusion":"failure","html_url":"https://ci/lint"}]}"#;
            return json_response(body);
        }
        if path.contains("/repos/o/r") {
            return json_response(r#"{"default_branch":"main","html_url":"https://github.com/o/r"}"#);
        }
        json_response("[]")
    }))
    .await?;
    let config = ForgeConfig {
        budget_per_hour: 10_000,
        ..ForgeConfig::default()
    };
    let forge: Arc<dyn Forge> = Arc::new(GithubForge::with_config(&mock.base(), &config));
    let refresher = ForgeRefresher::new(Arc::clone(&forge));
    let repo_ref = ForgeRepoRef {
        host: "github.com".into(),
        owner: "o".into(),
        repo: "r".into(),
    };
    // Prime the M75 cache the production path uses: the check-runs mock
    // answers failure for the checked-out branch.
    refresher
        .refresh_branch_ci_with(&repo, &repo_ref, "feature/x", &forge)
        .await?;
    mock.shutdown();

    let platform = FakePlatform::new();
    let first = assemble_dashboard(inputs(&platform, &root, "ci-repo", &[]))?;
    // The dashboard data carries the structured branch CI (M75 T3 / A2).
    let project = first
        .0
        .iter()
        .find(|project| project.repo_name == "ci-repo")
        .unwrap_or_else(|| panic_with("ci-repo missing from the dashboard"));
    let ci = project
        .branch_ci
        .as_ref()
        .unwrap_or_else(|| panic_with("branch_ci missing from the payload"));
    assert_eq!(
        ci.state, "failure",
        "T3: the failing state rides the payload"
    );
    assert_eq!(ci.branch, "feature/x");
    assert_eq!(
        ci.failing_checks
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        vec!["lint"],
        "A2: failing check names are available to rules and context packs"
    );

    // Exactly one CI-failed notification for the (repo, branch, head) (INV-14).
    let ci_alerts = platform
        .notifier
        .recorded()
        .iter()
        .filter(|payload| payload.kind == AlertKind::CiFailed)
        .count();
    assert_eq!(
        ci_alerts, 1,
        "T3: one 'CI failed on feature/x' notification"
    );
    let recorded = platform.notifier.recorded();
    let recorded_first = recorded
        .iter()
        .find(|payload| payload.kind == AlertKind::CiFailed)
        .unwrap_or_else(|| panic_with("the CI notification vanished"));
    assert_eq!(recorded_first.repo_name, "ci-repo");
    assert_eq!(recorded_first.raw_title, "CI failed on feature/x");

    // A second assembly observes the same failure: deduplicated, no spam.
    let _ = assemble_dashboard(inputs(&platform, &root, "ci-repo", &[]))?;
    let ci_alerts_after = platform
        .notifier
        .recorded()
        .iter()
        .filter(|payload| payload.kind == AlertKind::CiFailed)
        .count();
    assert_eq!(
        ci_alerts_after, 1,
        "INV-14: exactly once per (repo, branch, head)"
    );
    Ok(())
}

#[tokio::test]
async fn muted_repo_stays_silent_on_ci_failure() -> anyhow::Result<()> {
    let root = std::env::temp_dir().join(format!(
        "braid-m75-t3-mute-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos())
    ));
    let repo = seed_repo(&root, "muted-repo")?;
    let mock = MockForge::spawn(Arc::new(|path| {
        if path.contains("/check-runs") {
            return json_response(
                r#"{"head_sha":"abc1234def5678","check_runs":[{"name":"build","status":"completed","conclusion":"failure","html_url":"https://ci/build"}]}"#,
            );
        }
        if path.contains("/repos/o/r") {
            return json_response(r#"{"default_branch":"main","html_url":"https://github.com/o/r"}"#);
        }
        json_response("[]")
    }))
    .await?;
    let config = ForgeConfig {
        budget_per_hour: 10_000,
        ..ForgeConfig::default()
    };
    let forge: Arc<dyn Forge> = Arc::new(GithubForge::with_config(&mock.base(), &config));
    let refresher = ForgeRefresher::new(Arc::clone(&forge));
    let repo_ref = ForgeRepoRef {
        host: "github.com".into(),
        owner: "o".into(),
        repo: "r".into(),
    };
    refresher
        .refresh_branch_ci_with(&repo, &repo_ref, "feature/x", &forge)
        .await?;
    mock.shutdown();

    let platform = FakePlatform::new();
    let _ = assemble_dashboard(inputs(&platform, &root, "muted-repo", &["muted-repo"]))?;
    let ci_alerts = platform
        .notifier
        .recorded()
        .iter()
        .filter(|payload| payload.kind == AlertKind::CiFailed)
        .count();
    assert_eq!(ci_alerts, 0, "T3: a muted repository stays silent");
    Ok(())
}

/// Test-only panic helper (workspace lints deny `expect`/`unwrap`).
fn panic_with(message: &str) -> ! {
    eprintln!("test fixture failed: {message}");
    std::process::exit(1)
}
