//! M75 — Branch-level CI status (`docs/milestones/M75.md`), tested against a
//! hand-rolled local HTTP mock (same harness convention as
//! `forge_github.rs`: no new test dependency, deterministic responses).
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//! - **M75 A1** — "Push → status flips to pending within one refresh cycle
//!   and resolves without local changes."
//! - **M75 A2** — "Failing check names are available to rules and context
//!   packs (M145)."
//!
//! Plan tasks pinned: **T1** ("Fetch check runs/status for the checked-out
//!   branch's remote head and default branch with TTL (30 s active, 5 min
//!   idle) and `ETags`"), **T2** ("Model `CiState{pending, success, failure,
//!   neutral, unknown}` with failing check names and URLs"), **T4**
//!   ("Handle forks, detached HEAD, and branches without upstream").

use braid_git::forge::{CiState, Forge};
use braid_git::forge_github::{ForgeConfig, GithubForge};
use braid_git::forge_worker::{CiCache, ForgeRefresher};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// The responder signature: `(request path, raw headers) -> full response
/// bytes`.
type Responder = Arc<dyn Fn(&str, &str) -> Vec<u8> + Send + Sync>;

/// A tiny deterministic HTTP/1.1 mock (`forge_github`.rs convention).
struct MockForge {
    addr: String,
    hits: Arc<AtomicUsize>,
    handle: tokio::task::JoinHandle<()>,
}

impl MockForge {
    async fn spawn(answer: Responder) -> anyhow::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?.to_string();
        let hits = Arc::new(AtomicUsize::new(0));
        let hit_counter = Arc::clone(&hits);
        let handle = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let answer = Arc::clone(&answer);
                let hits = Arc::clone(&hit_counter);
                tokio::spawn(async move {
                    let _ = serve_one(stream, answer, hits).await;
                });
            }
        });
        Ok(Self { addr, hits, handle })
    }

    fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }

    fn shutdown(self) {
        self.handle.abort();
    }
}

async fn serve_one(
    stream: TcpStream,
    answer: Responder,
    hits: Arc<AtomicUsize>,
) -> std::io::Result<()> {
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
    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_string();
    hits.fetch_add(1, Ordering::SeqCst);
    let body = answer(&path, &headers);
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

/// A 200 JSON response carrying the `ETag` the provider stores for the
/// conditional replay (M75 T1: "with … `ETags`").
fn ok_json_with_etag(body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: W/\"v1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// A check-runs document for one ref: `runs` are `(name, status, conclusion)`
/// triples; `head` overrides the document's `head_sha`.
fn check_runs_doc(head: &str, runs: &[(&str, &str, &str)]) -> String {
    let items: Vec<String> = runs
        .iter()
        .map(|(name, status, conclusion)| {
            let url = format!("https://ci.example.com/{}/{name}", head.get(0..7).unwrap_or(head));
            let conclusion_text = format!(r#""{conclusion}""#);
            format!(
                r#"{{"name":"{name}","status":"{status}","conclusion":{conclusion_text},"html_url":"{url}","head_sha":"{head}"}}"#,
            )
        })
        .collect();
    format!(
        r#"{{"head_sha":"{head}","total_count":{},"check_runs":[{}]}}"#,
        items.len(),
        items.join(",")
    )
}

/// Seeds a real git repo: one commit on `main`, an optional feature branch
/// (with or without upstream tracking), an `origin` remote pointing at the
/// given URL.
struct RepoFixture {
    path: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

/// Per-test repo knobs: a feature branch (with or without upstream tracking)
/// and/or a detached HEAD.
struct RepoSpec {
    feature_branch: bool,
    upstream: bool,
    detached: bool,
}

fn seed_repo(spec: &RepoSpec, origin_url: &str) -> anyhow::Result<RepoFixture> {
    let dir = tempfile::tempdir()?;
    let repo = dir.path().join("r");
    std::fs::create_dir_all(&repo)?;
    std::fs::write(repo.join("seed.txt"), "seed\n")?;
    let mut steps: Vec<Vec<&str>> = vec![
        vec!["init", "-b", "main"],
        vec!["config", "user.email", "ci@contextbraid.dev"],
        vec!["config", "user.name", "CI"],
        vec!["add", "."],
        vec!["commit", "-m", "feat: seed"],
        vec!["remote", "add", "origin", origin_url],
    ];
    if spec.feature_branch {
        steps.push(vec!["checkout", "-b", "feature/x"]);
        if spec.upstream {
            // An upstream that tracks a branch on the origin remote.
            steps.push(vec!["config", "branch.feature/x.remote", "origin"]);
            steps.push(vec![
                "config",
                "branch.feature/x.merge",
                "refs/heads/feature/x",
            ]);
        }
    }
    if spec.detached {
        steps.push(vec!["checkout", "--detach"]);
    }
    for args in &steps {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .output()?;
        anyhow::ensure!(out.status.success(), "git {args:?} failed");
    }
    Ok(RepoFixture {
        path: repo,
        _dir: dir,
    })
}

fn provider(base: &str) -> GithubForge {
    let config = ForgeConfig {
        budget_per_hour: 10_000,
        ..ForgeConfig::default()
    };
    GithubForge::with_config(base, &config)
}

// ---------------------------------------------------------------------------
// A2 — failing check names and URLs surface (rules and context packs)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn m75_a2_failing_check_names_surfaced() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|path, _headers| {
        if path.contains("/check-runs") {
            // The check-runs endpoint the provider must use.
            return json_response(&check_runs_doc(
                "abc1234def5678",
                &[
                    ("build", "completed", "success"),
                    ("lint", "completed", "failure"),
                    ("tests", "completed", "timed_out"),
                ],
            ));
        }
        if path.contains("/repos/o/r") {
            return json_response(
                r#"{"default_branch":"main","html_url":"https://github.com/o/r"}"#,
            );
        }
        json_response("[]")
    }))
    .await?;
    let forge = provider(&mock.base());
    let repo_ref = braid_git::forge::ForgeRepoRef {
        host: "github.com".into(),
        owner: "o".into(),
        repo: "r".into(),
    };
    let ci = forge.branch_ci(&repo_ref, "feature/x").await?;
    mock.shutdown();
    assert_eq!(
        ci.state,
        CiState::Failure,
        "A2: a failing conclusion fails the branch"
    );
    let names: Vec<&str> = ci.failing_checks.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["lint", "tests"],
        "A2: failing check names surface"
    );
    assert!(
        ci.failing_checks
            .iter()
            .all(|c| c.html_url.starts_with("https://ci.example.com/")),
        "A2: failing check URLs surface for rules and context packs"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// A1 — a remote push flips pending without any local change
// ---------------------------------------------------------------------------

#[tokio::test]
async fn m75_a1_push_flips_pending_without_local_changes() -> anyhow::Result<()> {
    let head = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let head_view = Arc::clone(&head);
    let mock = MockForge::spawn(Arc::new(move |path, _headers| {
        if path.contains("/check-runs") {
            // Before the push: success on the old head. After: pending on a
            // new head — the branch moved server-side only.
            if head_view.load(Ordering::SeqCst) {
                return json_response(&check_runs_doc(
                    "fedcba0987654321",
                    &[("build", "in_progress", "pending")],
                ));
            }
            return json_response(&check_runs_doc(
                "abc1234def5678",
                &[("build", "completed", "success")],
            ));
        }
        if path.contains("/repos/o/r") {
            return json_response(
                r#"{"default_branch":"main","html_url":"https://github.com/o/r"}"#,
            );
        }
        json_response("[]")
    }))
    .await?;
    let spec = RepoSpec {
        feature_branch: true,
        upstream: true,
        detached: false,
    };
    let fixture = seed_repo(&spec, "https://github.com/o/r.git")?;
    let refresher = ForgeRefresher::new(Arc::new(provider(&mock.base())));

    let first = refresher.refresh_branch_ci(&fixture.path).await?;
    assert_eq!(
        first.state,
        CiState::Success,
        "A1: the seeded head starts green"
    );

    // The push happens remotely; the working tree and HEAD never change.
    head.store(true, Ordering::SeqCst);
    let second = refresher.refresh_branch_ci(&fixture.path).await?;
    mock.shutdown();
    assert_eq!(
        second.state,
        CiState::Pending,
        "A1: status flips to pending within one refresh cycle and resolves without local changes"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// T4 — forks, detached HEAD, branches without upstream
// ---------------------------------------------------------------------------

#[tokio::test]
async fn m75_t4_detached_head_is_honest_unknown() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|path, _headers| {
        if path.contains("/repos/o/r") {
            return json_response(
                r#"{"default_branch":"main","html_url":"https://github.com/o/r"}"#,
            );
        }
        json_response(&check_runs_doc(
            "abc1234def5678",
            &[("build", "completed", "success")],
        ))
    }))
    .await?;
    let spec = RepoSpec {
        feature_branch: false,
        upstream: false,
        detached: true,
    };
    let fixture = seed_repo(&spec, "https://github.com/o/r.git")?;
    let refresher = ForgeRefresher::new(Arc::new(provider(&mock.base())));
    let ci = refresher.refresh_branch_ci(&fixture.path).await?;
    mock.shutdown();
    assert_eq!(
        ci.state,
        CiState::Unknown,
        "T4: a detached HEAD reports unknown instead of guessing (INV-15)"
    );
    Ok(())
}

#[tokio::test]
async fn m75_t4_branch_without_upstream_falls_back_to_default_branch() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|path, _headers| {
        if path.contains("/check-runs") {
            return json_response(&check_runs_doc(
                "abc1234def5678",
                &[("build", "in_progress", "pending")],
            ));
        }
        if path.contains("/repos/o/r") {
            return json_response(
                r#"{"default_branch":"main","html_url":"https://github.com/o/r"}"#,
            );
        }
        json_response("[]")
    }))
    .await?;
    let spec = RepoSpec {
        feature_branch: true,
        upstream: false,
        detached: false,
    };
    let fixture = seed_repo(&spec, "https://github.com/o/r.git")?;
    let refresher = ForgeRefresher::new(Arc::new(provider(&mock.base())));
    let ci = refresher.refresh_branch_ci(&fixture.path).await?;
    mock.shutdown();
    assert_eq!(
        ci.state,
        CiState::Pending,
        "T4: a branch without upstream falls back to the default branch's CI"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// T1 — TTL (30 s active, 5 min idle) and ETags on the cache
// ---------------------------------------------------------------------------

#[tokio::test]
async fn m75_t1_ttl_active_then_idle() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|path, _headers| {
        if path.contains("/check-runs") {
            return json_response(&check_runs_doc(
                "abc1234def5678",
                &[("build", "completed", "success")],
            ));
        }
        if path.contains("/repos/o/r") {
            return json_response(
                r#"{"default_branch":"main","html_url":"https://github.com/o/r"}"#,
            );
        }
        json_response("[]")
    }))
    .await?;
    // The plan's TTLs, shrunk for the test: active 30 s → 20 ms, idle 5 min
    // → 300 ms, activity window 5 min → 100 ms. Ratios are preserved.
    let cache = CiCache::new(
        Duration::from_millis(20),
        Duration::from_millis(300),
        Duration::from_millis(100),
    );
    let forge: Arc<dyn Forge> = Arc::new(provider(&mock.base()));
    let repo_ref = braid_git::forge::ForgeRepoRef {
        host: "github.com".into(),
        owner: "o".into(),
        repo: "r".into(),
    };

    cache
        .refresh("repo-a", &repo_ref, "feature/x", &forge)
        .await?;
    let fresh = cache.get("repo-a", "feature/x");
    assert!(
        fresh.is_some(),
        "T1: the entry serves within the active TTL"
    );
    let hits_after_first = mock.hits();

    // Still inside the active TTL: served from the cache, no new request.
    let _ = cache.get("repo-a", "feature/x");
    assert_eq!(
        mock.hits(),
        hits_after_first,
        "T1: cached entries cost no request"
    );

    // Past the active TTL (20 ms) while the repository still counts as
    // active (inside the 100 ms window): the entry expires — an active repo
    // re-fetches quickly so a push flips within one refresh cycle (A1).
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(
        cache.get("repo-a", "feature/x").is_none(),
        "T1: an active repository's entry expires at the active TTL"
    );

    // A refresh re-arms the cache. Then the repository goes idle (no
    // refresh triggers inside the activity window): the idle TTL (300 ms)
    // governs, so the entry stays fresh well past where the active TTL
    // would have dropped it — quiet repos cost no requests.
    cache
        .refresh("repo-a", &repo_ref, "feature/x", &forge)
        .await?;
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert!(
        cache.get("repo-a", "feature/x").is_some(),
        "T1: an idle repository's entry lives to the idle TTL"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        cache.get("repo-a", "feature/x").is_none(),
        "T1: past the idle TTL the entry expires"
    );
    mock.shutdown();
    Ok(())
}

#[tokio::test]
async fn m75_t1_etags_conditional_check_runs() -> anyhow::Result<()> {
    let seen_etag = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen = Arc::clone(&seen_etag);
    let mock = MockForge::spawn(Arc::new(move |path, headers| {
        if path.contains("/check-runs") {
            let mut guard = seen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.push(headers.to_string());
            if guard.len() == 1 {
                // First request: unconditional by design (no cache yet).
                return ok_json_with_etag(&check_runs_doc(
                    "abc1234def5678",
                    &[("build", "completed", "success")],
                ));
            }
            // The conditional replay: answer 304 with no body.
            return b"HTTP/1.1 304 Not Modified\r\nETag: W/\"v1\"\r\nConnection: close\r\n\r\n"
                .to_vec();
        }
        if path.contains("/repos/o/r") {
            return json_response(
                r#"{"default_branch":"main","html_url":"https://github.com/o/r"}"#,
            );
        }
        json_response("[]")
    }))
    .await?;
    let forge = provider(&mock.base());
    let repo_ref = braid_git::forge::ForgeRepoRef {
        host: "github.com".into(),
        owner: "o".into(),
        repo: "r".into(),
    };
    let first = forge.branch_ci(&repo_ref, "feature/x").await?;
    assert_eq!(first.state, CiState::Success);
    let second = forge.branch_ci(&repo_ref, "feature/x").await?;
    mock.shutdown();
    assert_eq!(
        second.state,
        CiState::Success,
        "T1: a 304 replay serves the cached check-runs document"
    );
    let requests = seen_etag
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert!(
        requests.len() == 2 && requests[1].to_lowercase().contains("if-none-match"),
        "T1: the replayed check-runs request is conditional (If-None-Match); got {requests:?}"
    );
    Ok(())
}
