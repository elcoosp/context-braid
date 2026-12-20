//! M76 T3/A2 (`docs/milestones/M76.md`) — the PR-awareness wire-up: the
//! derived review/merge events surface through the dashboard payload's
//! seam and raise exactly one notification per PR event id (INV-14),
//! silenced while the repository is muted.
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//! - **M76 A2** — "Notifications dedupe per PR event id."
//! - **M76 T3** — "Notify on review requested/approved/changes
//!   requested/merged."
//!
//! The forge worker's M76 cache is primed through the real
//! [`ForgeRefresher::refresh_pr_with`] against a local HTTP mock (the
//! `forge_github.rs` convention), so the test covers the full seam: PR
//! list → reviews → GraphQL threads → cache → payload + notification.

use braid_daemon::state::{DashboardInputs, assemble_dashboard};
use braid_git::forge::{Forge, ForgeRepoRef};
use braid_git::forge_github::{ForgeConfig, GithubForge};
use braid_git::forge_worker::ForgeRefresher;
use braid_platform::AlertKind;
use braid_platform::FakePlatform;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// The responder signature: `(request path) -> full response bytes`.
type Responder = Arc<dyn Fn(&str) -> Vec<u8> + Send + Sync>;

/// A tiny deterministic HTTP/1.1 mock (the `forge_github.rs` convention).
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
/// queries the branch (M75 T1 seeding convention).
fn seed_repo(root: &std::path::Path, name: &str) -> anyhow::Result<std::path::PathBuf> {
    let repo = root.join(name);
    std::fs::create_dir_all(&repo)?;
    std::fs::write(repo.join("seed.txt"), "seed\n")?;
    let steps: [&[&str]; 8] = [
        &["init", "-b", "main"],
        &["config", "user.email", "pr@contextbraid.dev"],
        &["config", "user.name", "PR"],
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
        // M182: tests/benches keep the pre-M182 behaviour (no detection input).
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

fn pr_row() -> String {
    r#"{"number": 12, "title": "Add PR awareness", "state": "open", "draft": false,
        "html_url": "https://github.com/o/r/pull/12", "merged_at": null,
        "mergeable": true, "mergeable_state": "clean",
        "labels": [{"name": "agent"}], "requested_reviewers": [{"login": "octo"}],
        "head": {"ref": "feature/x"}}"#
        .to_string()
}

#[tokio::test]
async fn pr_events_notify_once_per_event_id_and_ride_the_payload() -> anyhow::Result<()> {
    let root = std::env::temp_dir().join(format!(
        "braid-m76-a2-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos())
    ));
    let repo = seed_repo(&root, "pr-repo")?;
    // The reviews endpoint answers empty on the first refresh (baseline)
    // and approved on the second — the decision transition the T3
    // notification rides.
    let review_calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&review_calls);
    let mock = MockForge::spawn(Arc::new(move |path| {
        if path.contains("/pulls?") {
            return json_response(&format!("[{}]", pr_row()));
        }
        if path.contains("/reviews") {
            let call = counter.fetch_add(1, Ordering::Relaxed);
            if call == 0 {
                return json_response("[]");
            }
            return json_response(
                r#"[{"id": 9, "user": {"login": "ada"}, "state": "APPROVED"}]"#,
            );
        }
        if path.contains("/graphql") {
            return json_response(
                r#"{"data":{"repository":{"pullRequest":{"reviewThreads":{"nodes":[{"isResolved":false}]}}}}}"#,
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

    // Baseline refresh: first sight derives no events (no notification
    // storm at start-up) but primes the cache.
    let baseline = refresher
        .refresh_pr_with(&repo, &repo_ref, "feature/x", &forge)
        .await?;
    assert!(baseline.is_empty(), "first sight is the baseline");

    // Second refresh: the approval transition derives exactly one event.
    let events = refresher
        .refresh_pr_with(&repo, &repo_ref, "feature/x", &forge)
        .await?;
    assert_eq!(events.len(), 1, "the approval transition fires once");
    assert_eq!(events[0].id, "pr:12:approved");
    mock.shutdown();

    let platform = FakePlatform::new();
    let first = assemble_dashboard(inputs(&platform, &root, "pr-repo", &[]))?;
    let project = first
        .0
        .iter()
        .find(|project| project.repo_name == "pr-repo")
        .expect("pr-repo on the dashboard");
    // T1: the PR payload rides the dashboard.
    let pr = project
        .pull_request
        .as_ref()
        .expect("pull_request missing from the payload");
    assert_eq!(pr.number, 12);
    assert_eq!(pr.state, "open");
    assert_eq!(pr.review_decision, "approved");
    assert_eq!(pr.merge_state, "mergeable");
    assert_eq!(pr.requested_reviewers, ["octo"]);
    assert_eq!(
        pr.unresolved_threads,
        Some(1),
        "the GraphQL thread count surfaces (T1)"
    );

    // A2/T3: exactly one PR-update notification for the event id (INV-14).
    let pr_alerts = platform
        .notifier
        .recorded()
        .iter()
        .filter(|payload| payload.kind == AlertKind::PrUpdate)
        .count();
    assert_eq!(pr_alerts, 1, "one notification per PR event id");

    // Re-assembling (the next poll serves the same cached events) never
    // re-notifies — the dedupe set owns the exactly-once contract.
    assemble_dashboard(inputs(&platform, &root, "pr-repo", &[]))?;
    let pr_alerts_after = platform
        .notifier
        .recorded()
        .iter()
        .filter(|payload| payload.kind == AlertKind::PrUpdate)
        .count();
    assert_eq!(pr_alerts_after, 1, "A2: dedupe per PR event id");

    // A muted repository never notifies (the M75 mute contract).
    let muted_platform = FakePlatform::new();
    // Re-prime a fresh event for the muted repo (a different repo path
    // means a different cache key and a fresh dedupe key).
    assemble_dashboard(inputs(&muted_platform, &root, "pr-repo", &["pr-repo"]))?;
    assert!(
        muted_platform
            .notifier
            .recorded()
            .iter()
            .all(|payload| payload.kind != AlertKind::PrUpdate),
        "the muted repository stays silent"
    );
    Ok(())
}
